use super::*;
use std::sync::Arc;
fn key(mode: SchemaMode) -> SchemaKey {
    SchemaKey {
        unity_version: "2022.3.48f1c1".into(),
        class_id: 28.into(),
        script_id: None,
        mode,
    }
}
fn tpk(v: u8, cycle: bool, lzma: bool) -> Result<Vec<u8>> {
    fn word(b: &mut Vec<u8>, n: u32) {
        b.extend(n.to_le_bytes())
    }
    let mut b = vec![0; 8];
    word(&mut b, 0);
    word(&mut b, 1);
    word(&mut b, 28);
    word(&mut b, 1);
    b.extend([0; 8]);
    b.extend([1, 0, 0, 0, 0, 192, 0, 0, 1, 0]);
    word(&mut b, 1);
    b.extend([0; 8]);
    if v == 1 {
        b.push(2);
        word(&mut b, 2);
        b.extend([0, 0, 1, 0])
    } else {
        word(&mut b, 2);
        b.extend([0, 0, 1, 0, 7, 0, 0, 0])
    }
    word(&mut b, 2);
    for i in 0..2u8 {
        b.extend([i, 0, 2, 0]);
        word(&mut b, 4);
        b.extend([1, 0, 0]);
        word(&mut b, 0);
        if cycle && i == 0 {
            b.extend([1, 0, 0, 0])
        } else {
            b.extend([0, 0])
        }
    }
    word(&mut b, 3);
    for s in ["int", "UInt32", "Base"] {
        b.push(s.len() as u8);
        b.extend(s.as_bytes())
    }
    let mut h = b"TPK*".to_vec();
    h.extend([v, if lzma { 2 } else { 0 }, 0, 0, 0, 0, 0, 0]);
    let raw = b.len();
    #[cfg(feature = "write")]
    let b = if lzma {
        CompressionCodec::Lzma.compress(&b)?
    } else {
        b
    };
    word(&mut h, b.len() as u32);
    word(&mut h, raw as u32);
    h.extend(b);
    Ok(h)
}
#[test]
fn both_versions_and_modes() -> Result<()> {
    for v in [1, 2] {
        let b = tpk(v, false, v == 2 && cfg!(feature = "write"))?;
        let reg = TpkTypeTreeRegistry::from_bytes(&b)?;
        let common = reg
            .common_strings(&UnityVersion::parse("2022.3.48f1")?)
            .unwrap();
        assert_eq!(common.get(if v == 1 { 4 } else { 0 }), Some("UInt32"));
        assert_eq!(common.get(if v == 1 { 0 } else { 7 }), Some("int"));
        for (mode, ty) in [(SchemaMode::Editor, "int"), (SchemaMode::Release, "UInt32")] {
            let tree = reg.resolve(&key(mode))?.unwrap().tree;
            assert_eq!(tree.nodes()[0].type_name, ty);
        }
        let cycle = TpkTypeTreeRegistry::from_bytes(&tpk(v, true, false)?)?;
        assert!(cycle.resolve(&key(SchemaMode::Editor)).is_err());
        let mut bad = tpk(v, false, false)?;
        bad[28..32].fill(255);
        assert!(TpkTypeTreeRegistry::from_bytes(&bad).is_err());
    }
    Ok(())
}
#[test]
fn assetripper_lazy_errors_and_dedup() -> anyhow::Result<()> {
    use serde_json::json;
    let node = |ty| json!({"TypeName":ty,"Name":"Base","Level":0,"ByteSize":4,"Index":0,"Version":2,"TypeFlags":0,"MetaFlag":4294967295u32,"SubNodes":[]});
    let version = key(SchemaMode::Editor).unity_version;
    let dump = json!({"Version":version,"Classes":[{"TypeID":28,"EditorRootNode":node("int"),"ReleaseRootNode":node("UInt32")}]});
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(format!("{version}.json"));
    std::fs::write(&file, "broken")?;
    let reg = AssetRipperTypeTreeGeneratorRegistry::new_from_path(dir.path())?;
    assert!(reg.resolve(&key(SchemaMode::Editor)).is_err());
    std::fs::write(&file, dump.to_string())?;
    let results = std::thread::scope(|s| {
        let threads: Vec<_> = (0..8)
            .map(|_| s.spawn(|| reg.resolve(&key(SchemaMode::Editor)).unwrap().unwrap().tree))
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    for t in &results {
        assert!(Arc::ptr_eq(&results[0], t));
        assert_eq!(t.nodes()[0].meta_flags, u32::MAX);
        assert_eq!(t.nodes()[0].type_name, "int")
    }
    assert_eq!(
        reg.resolve(&key(SchemaMode::Release))?
            .unwrap()
            .tree
            .nodes()[0]
            .type_name,
        "UInt32"
    );
    Ok(())
}
#[test]
fn script_specific_beats_partial() -> Result<()> {
    use unity_asset_core::ScriptId;
    let mut k = key(SchemaMode::Release);
    k.class_id = 114.into();
    k.script_id = Some(ScriptId([1; 16]));
    let partial=JsonTypeTreeRegistry::from_reader(br#"{"schema":1,"entries":[{"class_id":114,"unity_version":"2022.*","type_tree":{"nodes":[{"type_name":"MonoBehaviour","name":"Base"}]}}]}"#.as_slice())?;
    assert_eq!(
        partial.resolve(&k)?.unwrap().coverage,
        SchemaCoverage::Partial
    );
    struct Generator;
    impl ScriptTypeTreeGenerator for Generator {
        fn generate(&self, _: &SchemaKey) -> Result<Option<TypeTree>> {
            TypeTree::new(vec![
                TypeNode::new(0, "MyScript", "Base"),
                TypeNode::new(1, "int", "x"),
            ])
            .map(Some)
        }
    }
    let both = CompositeTypeTreeRegistry(vec![
        Arc::new(partial),
        Arc::new(ScriptTypeTreeGeneratorRegistry::new(Arc::new(Generator))),
    ]);
    let first = both.resolve(&k)?.unwrap();
    assert_eq!(first.coverage, SchemaCoverage::Complete);
    assert!(Arc::ptr_eq(&first.tree, &both.resolve(&k)?.unwrap().tree));
    Ok(())
}

#[test]
fn script_resolution_prefers_complete_and_refuses_ambiguous_entries() -> Result<()> {
    let mut script_key = key(SchemaMode::Release);
    script_key.class_id = 114.into();
    let ambiguous = JsonTypeTreeRegistry::from_reader(
        br#"{"schema":2,"entries":[
        {"class_id":114,"type_tree":{"nodes":[{"type_name":"First","name":"Base"}]}},
        {"class_id":114,"type_tree":{"nodes":[{"type_name":"Second","name":"Base"}]}}
    ]}"#
        .as_slice(),
    )?;
    assert!(ambiguous.resolve(&script_key)?.is_none());
    assert!(
        ambiguous
            .resolve_script(&script_key, "Game", "Demo", "Player")?
            .is_none()
    );
    let partial = JsonTypeTreeRegistry::from_reader(
        br#"{"schema":2,"entries":[
        {"class_id":114,"type_tree":{"nodes":[{"type_name":"Header","name":"Base"}]}}
    ]}"#
        .as_slice(),
    )?;
    let complete = JsonTypeTreeRegistry::from_reader(br#"{"schema":2,"entries":[
        {"class_id":114,"assembly":"Game.dll","full_name":"Demo.Player","type_tree":{"nodes":[{"type_name":"Player","name":"Base"}]}}
    ]}"#.as_slice())?;
    let registry = CompositeTypeTreeRegistry(vec![Arc::new(partial), Arc::new(complete)]);
    let resolved = registry
        .resolve_script(&script_key, "Game", "Demo", "Player")?
        .unwrap();
    assert_eq!(resolved.coverage, SchemaCoverage::Complete);
    assert_eq!(resolved.tree.nodes()[0].type_name, "Player");
    Ok(())
}

#[test]
fn nested_json_registry() -> Result<()> {
    let registry=JsonTypeTreeRegistry::from_reader(br#"{"schema":1,"entries":[{"class_id":28,"type_tree":{"nodes":[{"type_name":"Texture2D","name":"Base","children":[{"type_name":"int","name":"m_Width"}]}]}}]}"#.as_slice())?;
    let t = registry.resolve(&key(SchemaMode::Release))?.unwrap().tree;
    let mut r = BinaryReader::new(&[12, 0, 0, 0], Endian::Little);
    let v = t.decode(&mut r, DecodeOptions::default())?;
    assert_eq!(v.get("m_Width").unwrap().as_i64(), Some(12));
    Ok(())
}

#[test]
fn legacy_json_wildcards_cover_editor_and_release() -> Result<()> {
    let json = r#"{"schema":1,"entries":[
        {"class_id":28,"unity_version":"","type_tree":{"nodes":[{"type_name":"Texture2D","name":"Base"}]}},
        {"class_id":114,"script_id":"01010101010101010101010101010101","unity_version":"","type_tree":{"nodes":[{"type_name":"Script","name":"Base"}]}},
        {"class_id":49,"mode":"Editor","type_tree":{"nodes":[{"type_name":"TextAsset","name":"Base"}]}}
    ]}"#;
    for json in [json.to_owned(), json.replace("schema\":1", "schema\":2")] {
        let registry = JsonTypeTreeRegistry::from_reader(json.as_bytes())?;
        for mode in [SchemaMode::Editor, SchemaMode::Release] {
            let mut k = key(mode);
            assert_eq!(
                registry.resolve(&k)?.unwrap().coverage,
                SchemaCoverage::Complete
            );
            k.class_id = 49.into();
            assert_eq!(registry.resolve(&k)?.is_some(), mode == SchemaMode::Editor);
            k.class_id = 114.into();
            k.script_id = Some(unity_asset_core::ScriptId([1; 16]));
            assert_eq!(
                registry.resolve(&k)?.unwrap().coverage,
                SchemaCoverage::Complete
            );
        }
    }
    Ok(())
}

#[cfg(feature = "builtin-tpk")]
#[test]
fn builtin_versions() -> Result<()> {
    let db = TpkTypeTreeRegistry::builtin()?;
    assert!(std::ptr::eq(db, TpkTypeTreeRegistry::builtin()?));
    let ids = db.class_ids();
    assert!(ids.is_sorted());
    let count = ids
        .iter()
        .filter(|&&id| db.resolve_latest(id).is_some())
        .count();
    assert_eq!((ids.len(), count), (415, 389));
    for (id, name) in [
        (1, "GameObject"),
        (4, "Transform"),
        (28, "Texture2D"),
        (114, "MonoBehaviour"),
        (83, "AudioClip"),
        (213, "Sprite"),
        (43, "Mesh"),
        (48, "Shader"),
        (21, "Material"),
    ] {
        for v in ["5.6.7f1", "2019.4.40f1", "2022.3.48f1", "6000.0.1f1"] {
            let mut k = key(SchemaMode::Release);
            k.class_id = unity_asset_core::ClassId(id);
            k.unity_version = v.into();
            let schema = db.resolve(&k)?.unwrap_or_else(|| panic!("{name} {v}"));
            assert_eq!(schema.tree.nodes()[0].type_name, name);
        }
    }
    Ok(())
}
