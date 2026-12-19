use super::*;
use unity_asset_core::{PathId, UnityValue};
fn le(b: &mut Vec<u8>, n: u32) {
    b.extend(n.to_le_bytes())
}
fn nul(b: &mut Vec<u8>, s: &str) {
    b.extend(s.as_bytes());
    b.push(0)
}
fn tree_data(b: &mut Vec<u8>, v: u32, shared: bool) {
    let reference = v >= 26 && !shared;
    let fields = if reference {
        vec![("Example", "Base")]
    } else {
        vec![("Example", "Base"), ("int", "a"), ("UInt8", "b")]
    };
    if v < 12 && v != 10 {
        for (i, (ty, name)) in fields.into_iter().enumerate() {
            nul(b, ty);
            nul(b, name);
            le(b, [5, 4, 1][i]);
            if v == 2 {
                le(b, 2)
            }
            if v != 3 {
                le(b, i as u32)
            }
            le(b, 0);
            le(b, 1);
            if v != 3 {
                le(b, 0)
            }
            le(b, if i == 0 { 2 } else { 0 })
        }
        return;
    }
    let mut payload = vec![];
    if v >= 23 {
        payload.extend(b"mhtt");
        le(&mut payload, 22)
    }
    let mut strings = vec![];
    let mut nodes = vec![];
    for (i, (ty, name)) in fields.iter().enumerate() {
        nodes.extend([1, 0, u8::from(i > 0), if reference { 32 } else { 0 }]);
        for s in [ty, name] {
            le(&mut nodes, strings.len() as u32);
            nul(&mut strings, s)
        }
        le(&mut nodes, [5, 4, 1][i]);
        le(&mut nodes, i as u32);
        le(&mut nodes, 0);
        if v >= 19 {
            nodes.extend([0; 8])
        }
    }
    le(&mut payload, fields.len() as u32);
    le(&mut payload, strings.len() as u32);
    payload.extend(nodes);
    payload.extend(strings);
    if v >= 23 {
        le(&mut payload, u32::from(reference));
        if reference {
            payload.extend([55; 16])
        }
        b.extend([if shared { 55 } else { 99 }; 16]);
        le(b, payload.len() as u32)
    }
    b.extend(payload)
}
pub(super) fn fixture(v: u32, trees: bool) -> Vec<u8> {
    fixture_data(v, trees, None)
}
fn fixture_data(v: u32, trees: bool, payload: Option<&[u8]>) -> Vec<u8> {
    let mut m = vec![];
    if v >= 7 {
        nul(&mut m, "2022.3.48f1")
    }
    if v >= 8 {
        le(&mut m, 19)
    }
    if v >= 13 {
        m.push(trees.into())
    }
    le(&mut m, 1);
    le(&mut m, 49);
    if v >= 16 {
        m.push(0)
    }
    if v >= 17 {
        m.extend((-1i16).to_le_bytes())
    }
    if v >= 13 {
        m.extend([4; 16])
    }
    if trees {
        tree_data(&mut m, v, false);
        if v >= 21 {
            le(&mut m, 1);
            le(&mut m, 12)
        }
    }
    if (7..14).contains(&v) {
        le(&mut m, 0)
    }
    le(&mut m, 2);
    let mut data = vec![];
    for id in [8i32, -42] {
        if v >= 14 {
            m.resize(m.len().next_multiple_of(4), 0);
            m.extend(i64::from(id).to_le_bytes())
        } else {
            m.extend(id.to_le_bytes())
        }
        le(&mut m, data.len() as u32);
        if v >= 22 {
            le(&mut m, 0)
        }
        le(&mut m, payload.map_or(5, |p| p.len() as u32));
        le(&mut m, if v < 16 { 49 } else { 0 });
        if v < 16 {
            m.extend([49, 0])
        }
        if v < 17 {
            m.extend([1, 0])
        }
        if matches!(v, 15 | 16) {
            m.push(1)
        }
        if let Some(p) = payload {
            data.extend(p);
            continue;
        }
        data.extend(id.to_le_bytes());
        data.extend([12, 0, 0, 0])
    }
    if v >= 11 {
        le(&mut m, 0)
    }
    le(&mut m, 0);
    if v >= 23 && trees {
        le(&mut m, 2);
        for name in ["Example", "Empty"] {
            le(&mut m, 0);
            m.push(0);
            m.extend(1i16.to_le_bytes());
            m.extend([7; 16]);
            m.extend([8; 16]);
            if name == "Example" {
                tree_data(&mut m, v, false)
            } else {
                m.extend([3; 16]);
                le(&mut m, 0)
            }
            nul(&mut m, name);
            nul(&mut m, "NS");
            nul(&mut m, "Assembly");
        }
    } else if v >= 20 {
        le(&mut m, 0)
    }
    if v >= 26 {
        le(&mut m, 1);
        tree_data(&mut m, v, true)
    }
    if v >= 5 {
        nul(&mut m, "comment")
    }
    let mut bytes = vec![];
    let offset = if v < 9 {
        32
    } else {
        (m.len() + if v >= 22 { 48 } else { 20 }).next_multiple_of(16)
    };
    let total = offset + data.len() + if v < 9 { m.len() + 1 } else { 0 };
    let len = (m.len() + usize::from(v < 9)) as u32;
    let small = if v >= 22 { 0 } else { 1 };
    for n in [len * small, total as u32 * small, v, offset as u32 * small] {
        bytes.extend(n.to_be_bytes())
    }
    if v >= 9 {
        bytes.extend([0; 4]);
        if v >= 22 {
            bytes.extend(len.to_be_bytes());
            bytes.extend((total as u64).to_be_bytes());
            bytes.extend((offset as u64).to_be_bytes());
            bytes.extend([3; 8])
        }
        bytes.extend(&m)
    }
    bytes.resize(offset, 0);
    bytes.extend(data);
    if v < 9 {
        bytes.push(0);
        bytes.extend(&m)
    }
    bytes
}
#[test]
fn legacy_extended_and_shared() -> Result<()> {
    for v in 1..=26 {
        let data = fixture(v, true);
        assert_eq!(
            sniff_unity_file_kind_with_len(&data[..48], data.len() as u64),
            Some(UnityFileKind::SerializedFile)
        );
        assert_eq!(
            sniff_unity_file_kind_with_len(&data[..48], data.len() as u64 + 1),
            None
        );
        let f = SerializedFile::from_bytes(data).unwrap_or_else(|e| panic!("v{v}: {e}"));
        assert_eq!(f.header().version, v);
        assert_eq!(f.objects()[0].path_id, PathId(8));
        assert_eq!(
            f.object(-42).unwrap().read()?.class.get("a"),
            Some(&UnityValue::Int(-42))
        );
        if v < 11 {
            assert_eq!(f.objects()[0].is_destroyed, 1)
        }
        if v >= 23 {
            assert_eq!(f.types()[0].blob.hash, [99; 16]);
            let key = ("Assembly".into(), "NS".into(), "Example".into());
            assert_eq!(f.ref_lookup().get(&key).unwrap().nodes().len(), 3);
            assert_eq!(f.ref_types()[0].script_id.unwrap().0, [7; 16]);
            assert!(f.ref_types()[1].type_tree.is_none());
            assert_eq!(f.types()[0].blob.version, 22)
        }
        if v >= 26 {
            assert_eq!(f.types()[0].blob.ref_hashes, vec![[55; 16]]);
            assert_eq!(f.shared_subtrees().len(), 1);
            assert_eq!(f.types()[0].type_tree.as_ref().unwrap().nodes().len(), 3)
        }
        #[cfg(feature = "write")]
        {
            let saved = SerializedFileWriter::save(&f, &SerializedFileEdits::new())?;
            let back = SerializedFile::from_bytes(saved)?;
            assert_eq!(back.objects()[0].path_id, PathId(-42));
            assert_eq!(back.objects()[1].path_id, PathId(8));
            assert_eq!(back.user_information(), f.user_information());
            assert_eq!(
                back.types()[0].blob.ref_hashes,
                f.types()[0].blob.ref_hashes
            );
            for h in f.handles() {
                let same = back.object(h.info().path_id).unwrap();
                assert_eq!(same.raw_data(), h.raw_data());
                assert_eq!(same.read()?.class.get("a"), h.read()?.class.get("a"));
            }
        }
    }
    Ok(())
}
#[test]
fn metadata_is_bounded() {
    let mut b = fixture(22, true);
    b[20..24].copy_from_slice(&12u32.to_be_bytes());
    assert!(SerializedFile::from_bytes(b).is_err());
    let mut b = fixture(23, true);
    let i = b.windows(4).position(|s| s == b"mhtt").unwrap();
    b[i] = 0;
    assert!(SerializedFile::from_bytes(b).is_err());
    let mut b = fixture(26, true);
    b.pop();
    assert!(SerializedFile::from_bytes(b).is_err());
}
#[cfg(feature = "write")]
#[test]
fn compose_rollback_and_external_identity() -> Result<()> {
    use unity_asset_core::Guid;
    let f = SerializedFile::from_bytes(fixture(26, true))?;
    let mut session = SerializedFileEditSession::new(&f);
    session.edit_object(-42, |c| {
        c.set("a", 123);
        Ok(())
    })?;
    session.edit_object(-42, |c| {
        assert_eq!(c.get("a"), Some(&UnityValue::Int(123)));
        c.set("b", 34);
        Ok(())
    })?;
    let pending = session.edits().get(-42).unwrap().to_vec();
    assert!(
        session
            .edit_object(-42, |c| {
                c.set("a", 0);
                Err(UnityAssetError::conflict("cancel"))
            })
            .is_err()
    );
    assert!(matches!(
        session.edit_object(-42, |c| {
            c.set("b", 256);
            Ok(())
        }),
        Err(UnityAssetError::TypeMismatch { .. })
    ));
    assert_eq!(session.edits().get(-42), Some(pending.as_slice()));
    for mutation in 0..3 {
        assert!(
            session
                .edit_object(-42, |c| {
                    match mutation {
                        0 => c.class_id = 1.into(),
                        1 => c.class_name = "Other".into(),
                        _ => c.set("extra", 1),
                    }
                    Ok(())
                })
                .is_err()
        );
        assert_eq!(session.edits().get(-42), Some(pending.as_slice()));
    }
    for (guid, type_) in [(1, 0), (2, 0), (2, 3), (1, 0)] {
        session.edits_mut().add_external(FileIdentifier {
            guid: Guid([guid; 16]),
            type_,
            path: "shared".into(),
            ..Default::default()
        })
    }
    let back = SerializedFile::from_bytes(SerializedFileWriter::save(&f, session.edits())?)?;
    assert_eq!(back.externals().len(), 3);
    assert_eq!(back.object(-42).unwrap().raw_data(), &[123, 0, 0, 0, 34]);
    assert_eq!(back.shared_subtrees().len(), 1);
    assert_eq!(back.ref_types()[1].blob.hash, [3; 16]);
    assert_eq!(back.ref_types()[0].old_type_hash, [8; 16]);
    Ok(())
}
#[cfg(feature = "write")]
#[test]
fn partial_is_read_only() -> Result<()> {
    let f = SerializedFile::from_bytes(fixture(22, false))?;
    let registry=JsonTypeTreeRegistry::from_reader(br#"{"schema":1,"entries":[{"class_id":49,"type_tree":{"nodes":[{"type_name":"Root","name":"Base"},{"type_name":"int","name":"a","level":1}]}}]}"#.as_slice())?;
    let o = ReadOptions {
        resolver: Some(&registry),
        ..Default::default()
    };
    assert_eq!(
        f.object(8).unwrap().read_with_options(o)?.coverage,
        SchemaCoverage::Partial
    );
    let mut s = SerializedFileEditSession::with_options(&f, o);
    assert!(s.edit_object(8, |_| Ok(())).is_err());
    assert!(s.edits().is_empty());
    Ok(())
}

#[cfg(feature = "write")]
#[test]
fn fixed_registry_edits_preserve_staged_payload() -> Result<()> {
    let f = SerializedFile::from_bytes(fixture(22, false))?;
    let registry = JsonTypeTreeRegistry::from_reader(
        br#"{"schema":2,"entries":[{"class_id":49,"type_tree":{"nodes":[
        {"type_name":"Host","name":"Base"},
        {"type_name":"ManagedReferencesRegistry","name":"registry","level":1,"byte_size":4},
        {"type_name":"Dynamic","name":"data","level":2,"byte_size":-1},
        {"type_name":"UInt8","name":"after","level":1}]}}]}"#
            .as_slice(),
    )?;
    let mut session = SerializedFileEditSession::with_options(
        &f,
        ReadOptions {
            resolver: Some(&registry),
            ..Default::default()
        },
    );
    session.edit_object(8, |c| {
        c.set("after", 99);
        Ok(())
    })?;
    for length in [0, 8] {
        assert!(
            session
                .edit_object(8, |c| {
                    c.set("registry", UnityValue::Bytes(vec![1; length]));
                    Ok(())
                })
                .is_err()
        );
        assert_eq!(session.edits().get(8).unwrap(), [8, 0, 0, 0, 99]);
    }
    Ok(())
}

#[cfg(feature = "builtin-tpk")]
#[test]
fn builtin_stripped_text_asset() -> Result<()> {
    let bytes = [
        3, 0, 0, 0, b'f', b'o', b'o', 0, 4, 0, 0, 0, b't', b'e', b'x', b't',
    ];
    let file = SerializedFile::from_bytes(fixture_data(22, false, Some(&bytes)))?;
    assert!(!file.enable_type_tree());
    let h = file.object(8).unwrap();
    assert_eq!(h.read()?.class.name(), Some("foo"));
    assert_eq!(h.read()?.bytes_read, bytes.len());
    let empty = JsonTypeTreeRegistry::default();
    let opts = ReadOptions {
        resolver: Some(&empty),
        ..Default::default()
    };
    assert_eq!(
        h.read_with_options(opts)?.coverage,
        SchemaCoverage::Complete
    );
    assert!(matches!(
        h.read_with_options(opts.with_builtin_tpk(false)),
        Err(UnityAssetError::NotFound(_))
    ));
    Ok(())
}
