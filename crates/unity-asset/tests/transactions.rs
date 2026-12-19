#![cfg(feature = "write")]
mod support;
use std::{fs, sync::Arc};
use support::*;
use unity_asset::{
    binary::{FileIdentifier, typetree::SchemaCoverage},
    *,
};
#[test]
fn typed_pointer_checks_the_target_class() -> Result<()> {
    let mut env = Environment::new();
    env.set_use_builtin_tpk(false);
    let registry = binary::typetree::JsonTypeTreeRegistry::from_reader(
        &br#"{
        "schema":2,"entries":[{"class_id":1,"type_tree":{"nodes":[
            {"type_name":"GameObject","name":"Base"},
            {"type_name":"int","name":"value","level":1},
            {"type_name":"int","name":"x","level":1},
            {"type_name":"int","name":"y","level":1},
            {"type_name":"int","name":"z","level":1}
        ]}}]}"#[..],
    )?;
    env.set_schema_resolver(Some(Arc::new(registry)));
    env.load_bytes("game.assets", opaque_class(1))?;
    let id = env.objects()?[0];
    env.get_typed::<typed::GameObjectRef>(id)?;
    let pointer = typed::TypedPPtr::<typed::Texture2DRef>::from_pptr(PPtr::new(0, -42));
    assert_eq!(pointer.resolve_untyped(&env, id)?, Some(id));
    assert!(pointer.resolve(&env, id).is_err());
    Ok(())
}
#[test]
fn rollback_schema_changes_and_encode_failure() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("main.assets");
    let data = opaque();
    fs::write(&path, &data)?;
    let mut env = Environment::load(&path)?;
    let id = env.objects()?[0];
    let rev = env.schema_revision();
    assert!(env.snapshot().get_object(id).is_err());
    env.set_schema_resolver(Some(Arc::new(Resolver(SchemaCoverage::Partial))));
    assert_eq!(env.schema_revision(), rev + 1);
    assert_eq!(
        env.snapshot().get_object(id)?.get("value"),
        Some(&17.into())
    );
    let mut edit = env.edit();
    assert!(matches!(
        edit.set_path(id, "value", 5),
        Err(UnityAssetError::Unsupported(_))
    ));
    assert!(edit.changes().is_empty());
    env.set_schema_resolver(Some(Arc::new(Resolver(SchemaCoverage::Complete))));
    let mut edit = env.edit();
    assert!(
        edit.edit_object(id, |c| {
            c.set("value", 91);
            Err(UnityAssetError::invalid_data("cancel"))
        })
        .is_err()
    );
    assert!(edit.changes().is_empty());
    edit.set_path(id, "value", 123)?;
    drop(edit);
    assert_eq!(
        env.snapshot().get_object(id)?.get("value"),
        Some(&17.into())
    );
    let mut edit = env.edit();
    edit.set_path(id, "value", u64::MAX)?;
    assert!(env.commit_in_place(&edit.finish()).is_err());
    assert_eq!(fs::read(path)?, data);
    assert_eq!(
        env.snapshot().get_object(id)?.get("value"),
        Some(&17.into())
    );
    assert!(env.edit().changes().is_empty());
    Ok(())
}
#[test]
fn overlay_composes_and_resolves_new_external_then_saves_twice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let main = dir.path().join("a.assets");
    let dep = dir.path().join("b.assets");
    fs::write(&main, opaque())?;
    fs::write(&dep, opaque())?;
    let mut env = Environment::load(&main)?;
    env.load_file(&dep)?;
    env.set_schema_resolver(Some(Arc::new(Resolver(SchemaCoverage::Complete))));
    let ids = env.objects()?;
    let (a, b) = (ids[0], ids[1]);
    let mut edit = env.edit();
    let external = FileIdentifier {
        path: "b.assets".into(),
        ..Default::default()
    };
    let file = edit.add_external(a, external.clone())?;
    assert_eq!(edit.add_external(a, external)?, file);
    let p = PPtr::new(file, -42);
    edit.set_path(a, "value", 33)?;
    edit.set_path(a, "link", p.to_unity_value())?;
    assert_eq!(edit.view().get_object(a)?.get("value"), Some(&33.into()));
    assert_eq!(edit.view().resolve_pptr(a, p)?, Some(b));
    assert_eq!(env.snapshot().resolve_pptr(a, p)?, None);
    assert_eq!(
        ObjectGraph::binary(&edit.view())?.outgoing(&a),
        &[(b, Reference::Binary(p))]
    );
    assert!(env.build_graph()?.outgoing(&a).is_empty());
    let changes = edit.finish();
    env.commit_in_place(&changes)?;
    assert!(matches!(
        env.commit_in_place(&changes),
        Err(UnityAssetError::Conflict(_))
    ));
    let mut edit = env.edit();
    edit.set_path(a, "value", 44)?;
    env.commit_in_place(&edit.finish())?;
    let mut reopened = Environment::load(main)?;
    reopened.set_schema_resolver(Some(Arc::new(Resolver(SchemaCoverage::Complete))));
    assert_eq!(
        reopened.snapshot().get_object(a)?.get("value"),
        Some(&44.into())
    );
    assert_eq!(reopened.snapshot().resolve_pptr(a, p)?, Some(b));
    assert_eq!(reopened.snapshot().externals(a)?.len(), 1);
    Ok(())
}
#[test]
fn binary_reference_diagnostics_distinguish_invalid_missing_unloaded_and_ambiguous() -> Result<()> {
    let mut env = Environment::new();
    let source = env.load_bytes("main.assets", opaque())?;
    env.load_bytes("left/dep.assets", opaque())?;
    env.load_bytes("right/dep.assets", opaque())?;
    env.set_schema_resolver(Some(Arc::new(Resolver(SchemaCoverage::Complete))));
    let id = ObjectId::Binary {
        source,
        file_index: 0,
        path_id: PathId(-42),
    };
    let mut edit = env.edit();
    let same_name = edit.add_external(
        id,
        FileIdentifier {
            path: "dep.assets".into(),
            ..Default::default()
        },
    )?;
    let unloaded = edit.add_external(
        id,
        FileIdentifier {
            path: "unloaded.assets".into(),
            ..Default::default()
        },
    )?;
    let duplicate = PPtr::new(same_name, -42);
    edit.set_path(id, "link", duplicate.to_unity_value())?;
    let view = edit.view();
    for (pointer, expected) in [
        (PPtr::new(unloaded, 0), Resolution::Null),
        (PPtr::new(unloaded, -42), Resolution::Unloaded),
        (PPtr::new(same_name, -41), Resolution::Missing),
        (PPtr::new(-1, -42), Resolution::Invalid),
        (PPtr::new(unloaded + 1, -42), Resolution::Invalid),
        (PPtr::new(0, -42), Resolution::Resolved(id)),
        (duplicate, Resolution::Ambiguous),
    ] {
        assert_eq!(view.resolve_pptr_detailed(id, pointer)?, expected);
    }
    assert!(matches!(
        ObjectGraph::binary(&view),
        Err(UnityAssetError::Conflict(_))
    ));
    let report = ReferenceReport::binary(&view)?;
    assert_eq!(
        report.counts,
        ReferenceCounts {
            ambiguous: 1,
            null: 2,
            ..Default::default()
        }
    );
    assert_eq!(
        report.issues,
        [ReferenceIssue {
            from: id,
            reference: Reference::Binary(duplicate),
            resolution: Resolution::Ambiguous
        }]
    );
    assert!(report.graph.outgoing(&id).is_empty());
    Ok(())
}
#[test]
fn export_disallows_collisions_and_preserves_project_relative_paths() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut env = Environment::new();
    for folder in ["a", "b"] {
        let p = dir.path().join(folder);
        fs::create_dir(&p)?;
        let p = p.join("common.ab");
        fs::copy(sample(), &p)?;
        env.load_file(&p)?;
    }
    let export = dir.path().join("out");
    let target = SaveTarget::ExportDir(export.clone());
    let prepare = |env: &Environment| -> Result<ChangeSet> {
        let mut edit = env.edit();
        for id in env
            .objects()?
            .into_iter()
            .filter(|id| id.path_id() == PathId(-3875358842991402074))
        {
            edit.set_path(id, "m_Name", "New")?;
        }
        Ok(edit.finish())
    };
    let changes = prepare(&env)?;
    assert!(matches!(
        env.plan_save(&changes, target.clone()),
        Err(UnityAssetError::Conflict(_))
    ));
    assert!(!export.exists());
    let env = Environment::load(dir.path())?;
    let changes = prepare(&env)?;
    let plan = env.plan_save(&changes, target)?;
    assert_eq!(
        plan.paths().collect::<Vec<_>>(),
        [export.join("a/common.ab"), export.join("b/common.ab")]
    );
    plan.write()?;
    assert!(export.join("a/common.ab").is_file());
    Ok(())
}
#[test]
fn real_bundle_stream_transaction_and_container_overlay() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("texture.ab");
    fs::copy(sample(), &path)?;
    let mut env = Environment::load(&path)?;
    let view = env.snapshot();
    let ids = env.objects()?;
    let texture = *ids
        .iter()
        .find(|id| id.path_id() == PathId(-3875358842991402074))
        .unwrap();
    let container = *ids
        .iter()
        .find(|&&id| view.get_object(id).unwrap().class_id.0 == 142)
        .unwrap();
    let orig = env.sources()[0].bundle().unwrap();
    let nodes = orig
        .nodes()
        .iter()
        .enumerate()
        .map(|(i, n)| Ok((n.name.clone(), n.flags, orig.node_bytes(i)?)))
        .collect::<Result<Vec<_>>>()?;
    assert!(
        nodes
            .iter()
            .any(|(name, flags, _)| *flags == 0 && name.ends_with(".resS"))
    );
    let mut edit = env.edit();
    let stream = "archive:/cab/new.resS";
    assert!(edit.write_stream_data(container, stream, b"bad").is_err());
    assert!(edit.changes().is_empty());
    edit.set_path(container, "m_Container[0].first", "pending/asset")?;
    assert_eq!(edit.view().find_by_container("pending/*")?.len(), 1);
    assert!(view.find_by_container("pending/*")?.is_empty());
    edit.set_path(texture, "m_Name", "Updated")?;
    assert_eq!(edit.write_stream_data(texture, stream, b"abc")?, 0);
    assert_eq!(
        edit.view().read_stream_data(texture, "NEW.ress", 0, 3)?,
        b"abc"
    );
    assert_eq!(edit.write_stream_data(texture, stream, b"next")?, 3);
    assert_eq!(
        edit.view().read_stream_data(texture, stream, 0, 7)?,
        b"abcnext"
    );
    env.commit_in_place(&edit.finish())?;
    let reopened = Environment::load(&path)?;
    let view = reopened.snapshot();
    let c = view.get_object(texture)?;
    assert_eq!(c.name(), Some("Updated"));
    assert_eq!(
        c.get_path("m_StreamData.offset")
            .and_then(UnityValue::as_u64),
        Some(3)
    );
    assert_eq!(
        c.get_path("m_StreamData.path").and_then(UnityValue::as_str),
        Some(stream)
    );
    assert_eq!(view.read_stream_data(texture, stream, 3, 4)?, b"next");
    let back = reopened.sources()[0].bundle().unwrap();
    assert_eq!(back.nodes().len(), nodes.len() + 1);
    for (i, (name, flags, data)) in nodes.iter().enumerate() {
        let n = &back.nodes()[i];
        assert_eq!((&n.name, n.flags), (name, *flags));
        if !n.is_serialized_file() {
            assert_eq!(back.node_bytes(i)?, *data)
        }
    }
    Ok(())
}

#[test]
fn existing_cab_append_preserves_shared_prefix_and_failed_append_is_invisible() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("existing.ab");
    fs::copy(sample(), &path)?;
    let mut env = Environment::load(&path)?;
    let view = env.snapshot();
    let ids = env.objects()?;
    let texture = *ids
        .iter()
        .find(|&&id| view.get_object(id).unwrap().class_id.0 == 28)
        .unwrap();
    let other = *ids
        .iter()
        .find(|&&id| view.get_object(id).unwrap().class_id.0 == 142)
        .unwrap();
    let original = env.sources()[0].bundle().unwrap();
    let (index, node) = original
        .nodes()
        .iter()
        .enumerate()
        .find(|(_, n)| n.name.ends_with(".resS"))
        .unwrap();
    let name = node.name.clone();
    let mut expected = original.node_bytes(index)?;
    let mut edit = env.edit();
    assert_eq!(
        edit.write_stream_data(texture, &name, b"a")?,
        expected.len() as u64
    );
    assert!(edit.write_stream_data(other, &name, b"b").is_err());
    assert_eq!(
        edit.write_stream_data(texture, &name, b"c")?,
        expected.len() as u64 + 1
    );
    expected.extend(b"ac");
    env.commit_in_place(&edit.finish())?;
    let b = env.sources()[0].bundle().unwrap();
    assert_eq!(b.nodes()[index].flags, 0);
    assert_eq!(b.node_bytes(index)?, expected);
    Ok(())
}

#[test]
fn commit_discovers_new_sibling_and_rejects_disk_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("a.assets");
    fs::write(&path, opaque())?;
    fs::write(dir.path().join("b.assets"), opaque())?;
    let mut env = Environment::load(&path)?;
    env.set_schema_resolver(Some(Arc::new(Resolver(SchemaCoverage::Complete))));
    assert_eq!(env.sources().len(), 1);
    let a = env.objects()?[0];
    let mut edit = env.edit();
    let file = edit.add_external(
        a,
        FileIdentifier {
            path: "b.assets".into(),
            ..Default::default()
        },
    )?;
    let p = PPtr::new(file, -42);
    edit.set_path(a, "link", p.to_unity_value())?;
    env.commit_in_place(&edit.finish())?;
    let target = env.snapshot().resolve_pptr(a, p)?.unwrap();
    assert!(env.source(target.source())?.is_dependency);
    assert_eq!(
        env.build_graph()?.outgoing(&a),
        &[(target, Reference::Binary(p))]
    );
    let mut edit = env.edit();
    edit.set_path(a, "value", 45)?;
    let mut changed = fs::read(&path)?;
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&path, &changed)?;
    assert!(matches!(
        env.commit_in_place(&edit.finish()),
        Err(UnityAssetError::Conflict(_))
    ));
    assert_eq!(fs::read(path)?, changed);
    Ok(())
}

#[test]
fn stream_edits_preserve_distinct_directory_nodes() -> Result<()> {
    use binary::{AssetBundle, BundleEdits, BundleWriter};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("streams.ab");
    let bundle = AssetBundle::from_bytes(fs::read(sample())?)?;
    let mut changes = BundleEdits::new();
    let a = "dirA/data.resS";
    let b = "dirB/data.resS";
    changes.add_file_bytes(a, vec![1], 0);
    changes.add_file_bytes(b, vec![2, 3], 0);
    fs::write(
        &path,
        BundleWriter::save(&bundle, &changes, Default::default())?,
    )?;
    let mut env = Environment::load(path)?;
    let id = env
        .objects()?
        .into_iter()
        .find(|&id| env.snapshot().get_object(id).unwrap().class_id.0 == 28)
        .unwrap();
    assert!(
        env.snapshot()
            .read_stream_data(id, "data.resS", 0, 1)
            .is_err()
    );
    let mut edit = env.edit();
    assert!(edit.write_stream_data(id, "data.resS", &[9]).is_err());
    assert_eq!(
        edit.write_stream_data(id, "archive:/dirB/data.resS", &[4])?,
        2
    );
    assert_eq!(edit.write_stream_data(id, a, &[5])?, 1);
    for (path, byte) in [("dirA/new.resS", 6), ("dirB/new.resS", 7)] {
        assert_eq!(edit.write_stream_data(id, path, &[byte])?, 0);
        assert_eq!(edit.view().read_stream_data(id, path, 0, 1)?, [byte]);
    }
    assert!(edit.view().read_stream_data(id, "new.resS", 0, 1).is_err());
    assert_eq!(edit.view().read_stream_data(id, b, 0, 3)?, [2, 3, 4]);
    assert_eq!(edit.view().read_stream_data(id, a, 0, 2)?, [1, 5]);
    env.commit_in_place(&edit.finish())?;
    assert_eq!(env.snapshot().read_stream_data(id, b, 0, 3)?, [2, 3, 4]);
    assert_eq!(env.snapshot().read_stream_data(id, a, 0, 2)?, [1, 5]);
    Ok(())
}

#[test]
fn pending_graph_does_not_invent_links_from_struct_fields() -> Result<()> {
    use binary::typetree::*;
    struct Plain;
    impl SchemaResolver for Plain {
        fn resolve(&self, _: &SchemaKey) -> Result<Option<ResolvedSchema>> {
            Ok(Some(ResolvedSchema {
                tree: Arc::new(TypeTree::new(vec![
                    TypeNode::new(0, "TextAsset", "Base"),
                    TypeNode::new(1, "int", "value"),
                    TypeNode::new(1, "Pair", "pair"),
                    TypeNode::new(2, "int", "m_FileID"),
                    TypeNode::new(2, "SInt64", "m_PathID"),
                ])?),
                coverage: SchemaCoverage::Complete,
            }))
        }
    }
    let mut bytes = opaque();
    let start = bytes.len() - 8;
    bytes[start..].copy_from_slice(&(-42i64).to_le_bytes());
    let mut env = Environment::new();
    env.load_bytes("plain.assets", bytes)?;
    env.set_schema_resolver(Some(Arc::new(Plain)));
    let id = env.objects()?[0];
    assert!(env.build_graph()?.outgoing(&id).is_empty());
    let mut edit = env.edit();
    edit.set_path(id, "value", 5)?;
    assert!(ObjectGraph::binary(&edit.view())?.outgoing(&id).is_empty());
    Ok(())
}

#[test]
fn export_rejects_file_directory_prefixes_and_normalizes_missing_paths() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let out = dir.path().join("missing/out");
    assert_eq!(
        save::destination_key(&out.join("../out/a"))?,
        save::destination_key(&out.join("a"))?
    );
    let mut env = Environment::new();
    let yaml = b"--- !u!1 &1\nGameObject:\n  m_Name: Old\n";
    env.load_bytes("a.split0", yaml.to_vec())?;
    let mut web = b"UnityWebData1.0\0".to_vec();
    let offset = web.len() as u32 + 17;
    for v in [offset, offset, yaml.len() as u32, 1] {
        web.extend(v.to_le_bytes());
    }
    web.push(b'b');
    web.extend(yaml);
    env.load_bytes("a", web)?;
    let mut edit = env.edit();
    let ids = env.objects()?;
    assert_eq!(ids.len(), 2);
    for id in ids {
        edit.set_path(id, "m_Name", "New")?;
    }
    assert!(matches!(
        env.plan_save(edit.changes(), SaveTarget::ExportDir(out.clone())),
        Err(UnityAssetError::Conflict(_))
    ));
    assert!(!out.exists());
    Ok(())
}

#[test]
fn batch_rejects_destination_drift_before_replacement() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    let out = dir.path().join("out");
    fs::create_dir_all(project.join("b"))?;
    for rel in ["a.asset", "b/last.asset"] {
        fs::write(
            project.join(rel),
            "--- !u!1 &1\nGameObject:\n  m_Name: Old\n",
        )?;
    }
    let env = Environment::load(&project)?;
    let mut edit = env.edit();
    for id in env.objects()? {
        edit.set_path(id, "m_Name", "New")?;
    }
    let mut plan = env.plan_save(edit.changes(), SaveTarget::ExportDir(out.clone()))?;
    fs::create_dir(&out)?;
    let first = out.join("a.asset");
    fs::write(&first, "unchanged")?;
    fs::write(out.join("b"), "blocks staging")?;
    assert!(plan.write().is_err());
    assert_eq!(fs::read(&first)?, b"unchanged");
    assert_eq!(fs::read_dir(&out)?.count(), 2);
    fs::remove_file(out.join("b"))?;
    fs::create_dir_all(out.join("b/last.asset"))?;
    let failure = plan.commit_detailed(&mut Environment::new()).unwrap_err();
    assert_eq!(failure.phase, SavePhase::Revalidate);
    assert_eq!(failure.failed.as_ref(), Some(&first));
    assert!(failure.committed.is_empty());
    assert_eq!(failure.pending, [out.join("b/last.asset")]);
    assert_eq!(fs::read(&first)?, b"unchanged");
    assert_eq!(fs::read_dir(out.join("b"))?.count(), 1);
    Ok(())
}

#[cfg(unix)]
#[test]
fn destination_resolves_links_above_missing_components() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::create_dir(root.join("real"))?;
    std::os::unix::fs::symlink(root.join("real"), root.join("alias"))?;
    assert_eq!(
        save::destination_key(&root.join("alias/missing/file"))?,
        save::destination_key(&root.join("real/missing/file"))?
    );
    Ok(())
}
