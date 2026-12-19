use unity_asset_binary::typetree::*;
use unity_asset_binary::*;
const SAMPLES: [&str; 4] = [
    "atlas_test",
    "banner_1",
    "char_118_yuki.ab",
    "xinzexi_2_n_tex",
];
fn sample(name: &str) -> Result<AssetBundle> {
    AssetBundle::from_bytes(std::fs::read(
        std::path::Path::new("tests/samples").join(name),
    )?)
}
#[test]
fn real_objects() -> Result<()> {
    let mut resources = 0;
    let mut containers = 0;
    for name in SAMPLES {
        let bundle = sample(name)?;
        assert!(!bundle.nodes().is_empty());
        for (i, node) in bundle.nodes().iter().enumerate() {
            assert_eq!(node.is_serialized_file(), node.flags & 4 != 0);
            if !node.is_serialized_file() {
                resources += 1;
                continue;
            }
            let file = bundle.serialized_file(i)?;
            assert!(!file.objects().is_empty());
            for h in file.handles() {
                let obj = h
                    .read()
                    .unwrap_or_else(|e| panic!("{name} {:?} {e}", h.info()));
                assert_eq!(obj.bytes_read, h.raw_data().len(), "{name} {:?}", h.info());
                assert_eq!(h.peek_name()?.as_deref(), obj.class.name());
                let expected = h
                    .schema(ReadOptions::default())?
                    .tree
                    .scan_pptrs_value(&obj.class)?;
                assert_eq!(h.scan_pptrs()?, expected, "{name} {:?}", h.info());
            }
            if let Some(c) = file.container()? {
                assert!(!c.entries.is_empty());
                assert!(!c.preload_table.is_empty());
                containers += 1;
            }
            #[cfg(feature = "write")]
            {
                let mut session = SerializedFileEditSession::new(&file);
                for h in file.handles() {
                    session.edit_object(h.info().path_id, |_| Ok(()))?;
                    assert!(
                        session.edits().get(h.info().path_id) == Some(h.raw_data()),
                        "{name} {:?}",
                        h.info()
                    );
                }
                let back = SerializedFile::from_bytes(SerializedFileWriter::save(
                    &file,
                    session.edits(),
                )?)?;
                for h in file.handles() {
                    assert!(h.raw_data() == back.object(h.info().path_id).unwrap().raw_data())
                }
            }
        }
    }
    assert!(resources > 0);
    assert!(containers > 0);
    Ok(())
}
#[cfg(feature = "write")]
#[test]
fn every_node_every_packer() -> Result<()> {
    use UnityPyPacker::*;
    for name in SAMPLES {
        let bundle = sample(name)?;
        assert!(!bundle.nodes().is_empty());
        for packer in [None, Lz4, Lz4Hc, Lzma, Original] {
            let bytes = BundleWriter::save(&bundle, &BundleEdits::new(), PackerOptions { packer })?;
            let back = AssetBundle::from_bytes(bytes)?;
            assert_eq!(bundle.nodes().len(), back.nodes().len());
            for (i, (a, b)) in bundle.nodes().iter().zip(back.nodes()).enumerate() {
                assert_eq!((&a.name, a.flags, a.size), (&b.name, b.flags, b.size));
                let raw = bundle.node_bytes(i)?;
                assert_eq!(raw.len(), a.size);
                assert!(raw == back.node_bytes(i)?, "{name} {packer:?} {}", a.name)
            }
        }
    }
    Ok(())
}
#[test]
fn external_tpk() -> Result<()> {
    let Some(path) = std::env::var_os("UNITY_ASSET_TPK_V2") else {
        return Ok(());
    };
    let tpk = TpkTypeTreeRegistry::from_path(path)?;
    for (s, expected) in [
        ("6000.5.0a8", "LoadableReference"),
        ("6000.6.0a3", "LoadableObjectId"),
    ] {
        let version = UnityVersion::parse(s)?;
        assert_eq!(
            tpk.common_strings(&version).unwrap().get(1209),
            Some(expected)
        );
        let key = SchemaKey {
            unity_version: s.into(),
            class_id: 28.into(),
            script_id: None,
            mode: SchemaMode::Release,
        };
        let tree = tpk.resolve(&key)?.unwrap().tree;
        assert_eq!(tree.nodes()[0].type_name, "Texture2D")
    }
    Ok(())
}
mod containers;
#[cfg(feature = "typetree-gen")]
mod generator;
mod registries;
mod schema;
mod serialized;
#[cfg(feature = "unitycn")]
mod unitycn;

#[test]
fn known_texture_and_owned_input() -> Result<()> {
    let path = "tests/samples/banner_1";
    let UnityFile::AssetBundle(bundle) = load_unity_file(path)? else {
        panic!("expected bundle")
    };
    let index = bundle
        .nodes()
        .iter()
        .position(DirectoryNode::is_serialized_file)
        .unwrap();
    let file = bundle.serialized_file(index)?;
    let handle = file.object(-3875358842991402074).unwrap();
    assert_eq!(handle.peek_name()?.as_deref(), Some("banner_1"));
    let class = handle.read()?.class;
    assert_eq!(class.get("m_Width").unwrap().as_i64(), Some(492));
    assert_eq!(class.get("m_Height").unwrap().as_i64(), Some(180));
    #[cfg(feature = "mmap")]
    {
        // SAFETY: the checked-in sample is read-only throughout this test.
        let UnityFile::AssetBundle(mapped) = (unsafe { load_unity_file_mmap(path)? }) else {
            panic!("expected bundle")
        };
        assert_eq!(mapped.node_bytes(index)?, bundle.node_bytes(index)?);
    }
    Ok(())
}
