use super::*;
use unity_asset_core::{PPtr, TypedArray, UnityValue as V};
fn tree(nodes: &[(u8, &str, &str)]) -> TypeTree {
    TypeTree::new(
        nodes
            .iter()
            .map(|&(l, t, n)| TypeNode::new(l, t, n))
            .collect(),
    )
    .unwrap()
}
fn check(t: &TypeTree, b: &[u8], opts: DecodeOptions, expected: &[PPtr]) -> Result<V> {
    let mut r = BinaryReader::new(b, Endian::Little);
    let mut skip = r;
    let mut scan = r;
    let v = t.decode(&mut r, opts)?;
    t.skip(&mut skip, opts)?;
    assert_eq!(t.scan_pptrs(&mut scan, opts)?, expected);
    for pos in [r.position(), skip.position(), scan.position()] {
        assert_eq!(pos, b.len())
    }
    #[cfg(feature = "write")]
    {
        let mut w = BinaryWriter::new(Endian::Little);
        t.encode(&mut w, &v, opts)?;
        assert_eq!(w.position()?, b.len());
        assert_eq!(w.into_bytes(), b)
    }
    Ok(v)
}
#[test]
fn aligned_four_way() -> Result<()> {
    let mut nodes = vec![
        TypeNode::new(0, "Root", "Base"),
        TypeNode::new(1, "UInt8", "flag"),
        TypeNode::new(1, "vector", "values"),
        TypeNode::new(2, "Array", "Array"),
        TypeNode::new(3, "int", "size"),
        TypeNode::new(3, "UInt16", "data"),
        TypeNode::new(1, "PPtr<GameObject>", "ref"),
        TypeNode::new(2, "int", "m_FileID"),
        TypeNode::new(2, "SInt64", "m_PathID"),
        TypeNode::new(1, "UInt64", "max"),
    ];
    nodes[1].meta_flags = 0x4000;
    nodes[3].meta_flags = 0x4000;
    let t = TypeTree::new(nodes)?;
    let mut b = vec![5, 0, 0, 0, 1, 0, 0, 0, 34, 1, 0, 0, 3, 0, 0, 0];
    b.extend((-9876543210i64).to_le_bytes());
    b.extend(u64::MAX.to_le_bytes());
    let v = check(
        &t,
        &b,
        DecodeOptions::default(),
        &[PPtr::new(3, -9876543210)],
    )?;
    assert_eq!(v.get("max"), Some(&V::UInt(u64::MAX)));
    assert_eq!(
        v.get("values").unwrap().as_typed_array(),
        Some(&TypedArray::U16(vec![290]))
    );
    for n in [0, 4, 8, 12, 16, 24, b.len() - 1] {
        let mut r = BinaryReader::new(&b[..n], Endian::Little);
        assert!(matches!(
            t.decode(&mut r, DecodeOptions::default()),
            Err(UnityAssetError::OutOfBounds { .. })
        ));
        assert!(t.skip(&mut r, DecodeOptions::default()).is_err());
        assert!(t.scan_pptrs(&mut r, DecodeOptions::default()).is_err())
    }
    Ok(())
}
#[test]
fn binary_strings_and_large_blobs() -> Result<()> {
    let t = tree(&[
        (0, "TextAsset", "Base"),
        (1, "string", "m_Script"),
        (1, "TypelessData", "data"),
    ]);
    let mut b = vec![3, 0, 0, 0, 255, 0, 254, 0];
    let len = 4_800_007u32;
    b.extend(len.to_le_bytes());
    b.resize(12 + len as usize, 42);
    for mode in [DecodeMode::Strict, DecodeMode::Lenient] {
        let v = check(
            &t,
            &b,
            DecodeOptions {
                mode,
                ..Default::default()
            },
            &[],
        )?;
        assert_eq!(v.get("m_Script"), Some(&V::Bytes(vec![255, 0, 254])));
        assert_eq!(v.get("data").unwrap().as_bytes().unwrap(), &b[12..]);
    }
    let mut o = DecodeOptions::default();
    o.limits.max_bytes = 512;
    assert!(matches!(
        t.decode(&mut BinaryReader::new(&b, Endian::Little), o),
        Err(UnityAssetError::LimitExceeded { .. })
    ));
    Ok(())
}
#[cfg(feature = "write")]
#[test]
fn numeric_overflows() {
    for (ty, value) in [
        ("UInt8", V::Int(-1)),
        ("SInt8", V::Int(128)),
        ("SInt16", V::Int(-32769)),
        ("UInt16", V::Int(65536)),
        ("SInt32", V::UInt(1 << 31)),
        ("UInt32", V::UInt(1 << 32)),
        ("SInt64", V::UInt(u64::MAX)),
        ("UInt64", V::Int(-1)),
    ] {
        let t = tree(&[(0, ty, "Base")]);
        assert!(
            matches!(
                t.encode(
                    &mut BinaryWriter::new(Endian::Big),
                    &value,
                    DecodeOptions::default()
                ),
                Err(UnityAssetError::TypeMismatch { .. })
            ),
            "{ty}"
        )
    }
}
#[test]
fn arrays() -> Result<()> {
    for (ty, width) in [
        ("UInt8", 1),
        ("SInt8", 1),
        ("char", 1),
        ("SInt16", 2),
        ("UInt16", 2),
        ("SInt32", 4),
        ("UInt32", 4),
        ("float", 4),
        ("double", 8),
        ("SInt64", 8),
        ("UInt64", 8),
    ] {
        let t = tree(&[(0, "Array", "items"), (1, "int", "size"), (1, ty, "data")]);
        let mut b = vec![2, 0, 0, 0];
        b.resize(4 + 2 * width, 1);
        let v = check(&t, &b, DecodeOptions::default(), &[])?;
        if width == 1 {
            assert_eq!(v, V::Bytes(vec![1, 1]))
        } else {
            assert_eq!(v.as_typed_array().unwrap().len(), 2)
        }
        b[..4].fill(255);
        assert!(
            t.decode(
                &mut BinaryReader::new(&b, Endian::Little),
                DecodeOptions::default()
            )
            .is_err()
        )
    }
    Ok(())
}
#[test]
fn managed_references_and_opaque_fallback() -> Result<()> {
    let t = tree(&[
        (0, "MonoBehaviour", "Base"),
        (1, "ManagedReferencesRegistry", "registry"),
        (2, "ReferencedObject", "entry"),
        (3, "TypeInfo", "type"),
        (4, "string", "class"),
        (4, "string", "ns"),
        (4, "string", "asm"),
        (3, "ReferencedObjectData", "data"),
    ]);
    let nested = tree(&[
        (0, "C", "Base"),
        (1, "PPtr<Object>", "p"),
        (2, "int", "m_FileID"),
        (2, "SInt64", "m_PathID"),
    ]);
    let mut refs = RefTypes::new();
    refs.insert(("A".into(), "N".into(), "C".into()), nested.into());
    let mut b = vec![];
    for c in b"CNA" {
        b.extend([1, 0, 0, 0, *c, 0, 0, 0])
    }
    b.extend(0i32.to_le_bytes());
    b.extend((-7i64).to_le_bytes());
    let v = check(
        &t,
        &b,
        DecodeOptions {
            ref_types: Some(&refs),
            ..Default::default()
        },
        &[PPtr::new(0, -7)],
    )?;
    assert_eq!(
        v.get_path("registry.entry.data.p.m_PathID"),
        Some(&V::Int(-7))
    );
    let v = check(&t, &b, DecodeOptions::default(), &[])?;
    assert_eq!(v.get("registry"), Some(&V::Bytes(b)));
    Ok(())
}
#[test]
fn bounds_and_versions() -> Result<()> {
    assert!(TypeTree::new(vec![TypeNode::new(1, "int", "x")]).is_err());
    let data = DataView::from(vec![1; 50]).subview(10..20)?;
    assert!(data.subview(0..11).is_err());
    let mut r = BinaryReader::new(&data, Endian::Big);
    r.seek(9)?;
    assert!(r.align(4).is_err());
    assert!(r.align(0).is_err());
    assert!(r.read_slice(usize::MAX).is_err());
    let cn = UnityVersion::parse("2022.3.48f1c1")?;
    assert_eq!(cn.postfix, "c1");
    assert_eq!(cn.packed(), UnityVersion::parse("2022.3.48f1")?.packed());
    assert_eq!(UnityVersion::parse("1.2.3t4")?.channel, Some('t'));
    assert!(UnityVersion::parse("6000.0.0f1")?.supports_unity_fs());
    assert!(!UnityVersion::parse("5.2.1")?.supports_unity_fs());
    assert_eq!(size_of::<ObjectHandle>(), 16);
    assert!(size_of::<UnityFile>() <= 64);
    Ok(())
}

#[test]
fn unaligned_start_and_aligned_elements() -> Result<()> {
    for (ty, b) in [
        ("UInt16", vec![42, 2, 0, 0, 0, 9, 0, 0, 7, 0, 0, 0]),
        (
            "UInt32",
            vec![42, 2, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0],
        ),
        ("UInt8", vec![42, 2, 0, 0, 0, 9, 0, 0, 7, 0, 0, 0]),
    ] {
        let mut nodes = vec![
            TypeNode::new(0, "Root", "Base"),
            TypeNode::new(1, "UInt8", "prefix"),
            TypeNode::new(1, "Array", "values"),
            TypeNode::new(2, "int", "size"),
            TypeNode::new(2, ty, "data"),
        ];
        nodes[4].meta_flags = 0x4000;
        let value = check(&TypeTree::new(nodes)?, &b, DecodeOptions::default(), &[])?;
        let data = value.get("values").unwrap();
        if ty == "UInt8" {
            assert_eq!(data.as_bytes(), Some([9, 7].as_slice()))
        } else {
            assert_eq!(
                data.as_typed_array().unwrap().to_unity_values(),
                vec![V::UInt(9), V::UInt(7)]
            )
        }
    }
    Ok(())
}
#[test]
fn big_endian_and_limits() -> Result<()> {
    let t = tree(&[
        (0, "Array", "items"),
        (1, "int", "size"),
        (1, "UInt16", "data"),
    ]);
    let bytes = [0, 0, 0, 2, 0x12, 0x34, 0xab, 0xcd];
    let mut r = BinaryReader::new(&bytes, Endian::Big);
    let mut o = DecodeOptions::default();
    o.limits.max_elements = 1;
    assert!(t.decode(&mut r, o).is_err());
    o.limits.max_elements = 2;
    assert_eq!(
        t.decode(&mut r, o)?,
        V::typed_array(TypedArray::U16(vec![0x1234, 0xabcd]))
    );
    #[cfg(feature = "write")]
    {
        let mut w = BinaryWriter::new(Endian::Big);
        t.encode(&mut w, &V::Array(vec![V::Int(0x1234), V::Int(0xabcd)]), o)?;
        assert_eq!(w.into_bytes(), bytes)
    }
    Ok(())
}

#[test]
fn fixed_registry_before_required_sibling() -> Result<()> {
    let mut reg = TypeNode::new(1, "ManagedReferencesRegistry", "registry");
    reg.byte_size = 4;
    reg.meta_flags = 0x4000;
    let t = TypeTree::new(vec![
        TypeNode::new(0, "Host", "Base"),
        reg,
        TypeNode::new(2, "UnsupportedDynamic", "data"),
        TypeNode::new(1, "int", "after"),
    ])?;
    let v = check(&t, &[1, 2, 3, 4, 9, 0, 0, 0], DecodeOptions::default(), &[])?;
    assert_eq!(v.get("registry"), Some(&V::Bytes(vec![1, 2, 3, 4])));
    assert_eq!(v.get("after"), Some(&V::Int(9)));
    Ok(())
}
#[test]
fn depth_is_bounded() {
    let mut nodes: Vec<_> = (0..=128)
        .map(|level| TypeNode::new(level, "Nested", "x"))
        .collect();
    nodes.push(TypeNode::new(129, "int", "value"));
    assert!(TypeTree::new(nodes).is_err());
    let t = tree(&[(0, "Root", "Base"), (1, "Sub", "sub"), (2, "int", "value")]);
    let mut options = DecodeOptions::default();
    options.limits.max_depth = 1;
    assert!(matches!(
        t.decode(&mut BinaryReader::new(&[1; 4], Endian::Little), options),
        Err(UnityAssetError::LimitExceeded { .. })
    ));
}
