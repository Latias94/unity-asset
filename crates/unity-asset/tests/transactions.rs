#![cfg(feature = "write")]
mod support;
use std::{fs, sync::Arc};
use support::*;
use unity_asset::{
    binary::{FileIdentifier, typetree::SchemaCoverage},
    *,
};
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
