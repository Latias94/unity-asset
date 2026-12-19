use super::*;
fn strz(b: &mut Vec<u8>, s: &str) {
    b.extend(s.as_bytes());
    b.push(0)
}
fn be(b: &mut Vec<u8>, x: u32) {
    b.extend(x.to_be_bytes())
}
fn fs(sig: &str, v: u32) -> Vec<u8> {
    let mut b = vec![];
    strz(&mut b, sig);
    be(&mut b, v);
    strz(&mut b, "5.x.x");
    strz(&mut b, "2022.3.48f1");
    let pos = b.len();
    b.extend([0; 8]);
    let mut table = vec![0; 16];
    be(&mut table, 3);
    for (len, off) in [(3u32, 32u64), (0, 8), (2, 0)] {
        be(&mut table, len);
        be(&mut table, len);
        table.extend([0; 2]);
        if v >= 9 {
            table.extend(off.to_be_bytes())
        }
    }
    be(&mut table, 1);
    table.extend(0u64.to_be_bytes());
    table.extend(5u64.to_be_bytes());
    be(&mut table, 0);
    strz(&mut table, "a.resS");
    be(&mut b, table.len() as u32);
    be(&mut b, table.len() as u32);
    be(&mut b, 64);
    if sig != "UnityFS" {
        b.push(71)
    }
    if v >= 7 {
        b.resize(b.len().next_multiple_of(16), 0)
    }
    b.extend(table);
    if v >= 9 {
        b.extend(b"de");
        b.extend([0; 30]);
        b.extend(b"abc")
    } else {
        b.extend(b"abcde")
    }
    let len = b.len() as u64;
    b[pos..pos + 8].copy_from_slice(&len.to_be_bytes());
    b
}
#[test]
fn fs_versions_and_extra_byte() -> Result<()> {
    for (sig, v) in [
        ("UnityFS", 6),
        ("UnityFS", 7),
        ("UnityFS", 8),
        ("UnityFS", 9),
        ("UnityRaw", 6),
        ("UnityWeb", 6),
    ] {
        let b = AssetBundle::from_bytes(fs(sig, v))?;
        assert_eq!(b.node_bytes(0)?, b"abcde");
        assert_eq!(b.blocks()[1].uncompressed_size, 0);
        if v == 9 {
            assert_eq!(b.blocks()[0].offset, 32)
        }
        if sig != "UnityFS" {
            assert_eq!(b.header.extra, 71)
        }
        #[cfg(feature = "write")]
        {
            let mut e = BundleEdits::new();
            let mut cab = WritableCab::new("b.resource", 0);
            assert_eq!(cab.append(&[9; 280000])?, 0);
            e.add_cab(cab);
            let back = AssetBundle::from_bytes(BundleWriter::save(
                &b,
                &e,
                PackerOptions {
                    packer: UnityPyPacker::Lz4,
                },
            )?)?;
            assert_eq!(back.header.extra, b.header.extra);
            assert_eq!(back.node_bytes(0)?, b"abcde");
            assert_eq!(back.node_bytes(1)?, vec![9; 280000]);
            assert_eq!(back.nodes()[1].flags, 0);
            assert_eq!(back.blocks().len(), 3);
            if v >= 9 {
                for block in back.blocks() {
                    assert_eq!(block.offset % 16, 0)
                }
            }
        }
    }
    Ok(())
}
#[test]
fn legacy() -> Result<()> {
    for v in 1..=5 {
        let mut b = vec![];
        strz(&mut b, "UnityRaw");
        be(&mut b, v);
        strz(&mut b, "3.5.0");
        strz(&mut b, "3.5.0f5");
        if v >= 4 {
            b.extend([0; 20])
        }
        let header = (b.len() + 24 + usize::from(v >= 2) * 4 + usize::from(v >= 3) * 4)
            .next_multiple_of(4) as u32;
        for n in [header + 19, header, 1, 1, 19, 19] {
            be(&mut b, n)
        }
        if v >= 2 {
            be(&mut b, header + 19)
        }
        if v >= 3 {
            be(&mut b, 16)
        }
        b.resize(header as usize, 0);
        be(&mut b, 1);
        strz(&mut b, "abc");
        be(&mut b, 16);
        be(&mut b, 3);
        b.extend(b"raw");
        let parsed = AssetBundle::from_bytes(b)?;
        assert_eq!(parsed.node_bytes(0)?, b"raw");
        #[cfg(feature = "write")]
        {
            let mut parsed = parsed;
            let mut edits = BundleEdits::new();
            edits.replace_file_bytes("abc", b"changed".to_vec());
            let asset = super::serialized::fixture(8, true);
            edits.add_file_bytes("mainData", asset.clone(), 0);
            edits.add_file_bytes("a/x.resS", asset, 0);
            edits.add_file_bytes("b/x.resS", vec![0; 16], 0);
            for sig in ["UnityRaw", "UnityWeb"] {
                parsed.header.signature = sig.into();
                let back = AssetBundle::from_bytes(BundleWriter::save(
                    &parsed,
                    &edits,
                    PackerOptions::default(),
                )?)?;
                assert_eq!(back.header.signature, sig);
                assert_eq!(back.node_bytes(0)?, b"changed");
                assert!(!back.nodes()[1].is_serialized_file());
                assert!(back.node_is_serialized_file(1));
                assert_eq!(back.serialized_file(1)?.objects().len(), 2);
                assert!(!back.node_is_serialized_file(2));
                assert_eq!(back.find_resource_node("archive://B/X.RESS")?, Some(3));
                assert_eq!(back.find_resource_node("/A/x.resS")?, Some(2));
                assert_eq!(back.find_resource_node("dir/abc")?, Some(0));
                assert!(back.find_resource_node("x.resS").is_err());
            }
        }
    }
    Ok(())
}
#[cfg(feature = "write")]
#[test]
fn chunk_fallback_flags_and_concurrent_reads() -> Result<()> {
    let mut b = AssetBundle::from_bytes(fs("UnityFS", 9))?;
    let mut bytes = vec![0u8; 128 << 10];
    let mut x = 7u32;
    for v in &mut bytes {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *v = x as u8;
    }
    bytes.extend([8; 128 << 10]);
    let mut edits = BundleEdits::new();
    edits.replace_file_bytes("a.resS", bytes.clone());
    for (version, flags, expected) in [
        ("2020.3.33f1", 0x200, 0),
        ("2020.3.34f1", 0x1600, 0x200),
        ("2021.3.2f1", 0x600, 0x200),
        ("2022.1.1f1", 0x1200, 0x200),
    ] {
        b.header.unity_revision = version.into();
        let options = PackerOptions {
            packer: UnityPyPacker::CustomFlags {
                data_flag: flags | 0x42,
                block_info_flag: 2,
            },
        };
        let back = AssetBundle::from_bytes(BundleWriter::save(&b, &edits, options)?)?;
        assert_eq!(back.header.flags, expected | 0x42);
        assert_eq!(back.blocks()[0].flags, 0);
        assert_eq!(back.blocks()[1].flags, 2);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| assert_eq!(back.node_bytes(0).unwrap(), bytes));
            }
        })
    }
    Ok(())
}
#[test]
fn short_web_and_subviews() -> Result<()> {
    let mut b = vec![];
    strz(&mut b, "TuanjieWebData");
    b.extend(19u32.to_le_bytes());
    let web = WebFile::from_bytes(b)?;
    assert!(web.files().is_empty());
    assert_eq!(web.signature, "TuanjieWebData");
    #[cfg(feature = "write")]
    {
        let mut edits = WebFileEdits::new();
        edits.add("x", vec![1]);
        edits.add("x", vec![2]);
        for p in [
            WebFilePacker::None,
            WebFilePacker::Gzip,
            WebFilePacker::Brotli,
        ] {
            let b = WebFileWriter::save(&web, &edits, p, None)?;
            if matches!(p, WebFilePacker::None) {
                let n = b.len();
                assert!(WebFile::from_view(DataView::from(b.clone()).subview(0..n - 1)?).is_err())
            }
            let back = WebFile::from_bytes(b)?;
            assert_eq!(back.signature, web.signature);
            assert_eq!(back.files().len(), 2);
            assert_eq!(back.entry(0)?.as_bytes(), [1]);
            assert_eq!(back.entry(1)?.as_bytes(), [2]);
            let mut e = WebFileEdits::new();
            e.replace(1, vec![3]);
            let again = WebFile::from_bytes(WebFileWriter::save(
                &back,
                &e,
                WebFilePacker::Original,
                None,
            )?)?;
            assert_eq!(again.entry(0)?.as_bytes(), [1]);
            assert_eq!(again.entry(1)?.as_bytes(), [3]);
        }
    }
    Ok(())
}
#[cfg(feature = "write")]
#[test]
fn exact_decompression() -> Result<()> {
    use CompressionCodec::*;
    let data = vec![11; 32768];
    for c in [None, Lz4, Lz4Hc, Lzma, Gzip, Brotli] {
        let b = c.compress(&data)?;
        assert_eq!(c.decompress(&b, data.len())?, data);
        for n in [0, data.len() - 1, data.len() + 1] {
            assert!(c.decompress(&b, n).is_err(), "{c:?} length {n}")
        }
        assert!(c.decode(&b, Option::None, 20, false).is_err())
    }
    let b = Lzma.encode(&data, true)?;
    assert_eq!(&b[5..13], &(data.len() as u64).to_le_bytes());
    assert_eq!(Lzma.decode(&b, Some(data.len()), data.len(), true)?, data);
    assert!(Lzma.decode(&b, Some(5), 100, true).is_err());
    Ok(())
}
#[test]
fn limits_and_corruption() {
    let limits = BundleLimits {
        max_blocks: 2,
        ..Default::default()
    };
    assert!(AssetBundle::parse(fs("UnityFS", 9).into(), limits).is_err());
    let mut bytes = fs("UnityFS", 9);
    let n = bytes.len();
    bytes.truncate(n - 1);
    assert!(AssetBundle::from_bytes(bytes).is_err());
    assert!(CompressionCodec::None.decompress(&[0], 2).is_err());
    assert!(CompressionCodec::Lz4.decompress(&[], usize::MAX).is_err());
}

#[test]
fn sniff_rejects_foreign_headers() {
    assert_eq!(
        sniff_unity_file_kind_prefix(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01"),
        None
    );
    for version in [8, 17, 22] {
        let mut data = super::serialized::fixture(version, true);
        let pos = if version >= 22 { 32 } else { 12 };
        data[pos..pos + 4].fill(255);
        assert_eq!(sniff_unity_file_kind_prefix(&data), None);
    }
}
#[cfg(feature = "write")]
#[test]
fn brotli_webfiles_are_discoverable() -> Result<()> {
    for sig in ["UnityWebData1.0", "TuanjieWebData1.0"] {
        let mut raw = vec![];
        strz(&mut raw, sig);
        raw.extend(((raw.len() + 4) as u32).to_le_bytes());
        let web = WebFile::from_bytes(raw)?;
        let mut edits = WebFileEdits::new();
        edits.add("item", vec![5; 512]);
        let bytes = WebFileWriter::save(&web, &edits, WebFilePacker::Brotli, None)?;
        assert_eq!(
            sniff_unity_file_kind_prefix(&bytes),
            Some(UnityFileKind::WebFile)
        );
        let UnityFile::WebFile(decoded) = load_view(bytes.into())? else {
            panic!()
        };
        assert_eq!(decoded.entry(0)?.as_bytes(), [5; 512]);
    }
    Ok(())
}
#[cfg(feature = "write")]
#[test]
fn caller_controls_block_limits() -> Result<()> {
    let bundle = AssetBundle::from_bytes(fs("UnityFS", 9))?;
    let mut edits = BundleEdits::new();
    edits.replace_file_bytes("a.resS", vec![0; 2048]);
    let bytes = BundleWriter::save(&bundle, &edits, PackerOptions::default())?;
    assert!(matches!(
        AssetBundle::parse(
            bytes.into(),
            BundleLimits {
                max_block_size: 1024,
                ..Default::default()
            }
        ),
        Err(unity_asset_core::UnityAssetError::LimitExceeded { .. })
    ));
    // Unknown output length used to reject even small streams with limits >256 MiB.
    let codec = CompressionCodec::Gzip;
    let data = codec.compress(&[7; 2048])?;
    assert_eq!(codec.decode(&data, None, 300 << 20, false)?, [7; 2048]);
    assert!(codec.decode(&data, None, 1024, false).is_err());
    Ok(())
}
