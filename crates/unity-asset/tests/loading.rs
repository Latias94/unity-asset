mod support;
use std::{fs, io::Write, sync::Arc};
use support::*;
use unity_asset::{binary::typetree::SchemaCoverage, *};
#[test]
fn project_is_lazy_and_incremental() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let guid = Guid([10; 16]);
    for folder in [
        "Library",
        "Temp",
        "Logs",
        ".git",
        ".vs",
        "obj",
        "bin",
        "UserSettings",
        "skip",
    ] {
        fs::create_dir(root.join(folder))?;
        fs::write(root.join(folder).join("bad.prefab"), "--- !u!1 &1")?;
    }
    fs::write(root.join(".gitignore"), "skip/\n")?;
    fs::write(
        root.join("scene.prefab"),
        "--- !u!1 &-1\nGameObject:\n  m_Name: First\n",
    )?;
    let meta = root.join("scene.prefab.meta");
    fs::write(
        &meta,
        format!("fileFormatVersion: 2\nguid: {}\n", guid.to_hex()),
    )?;
    let env = Environment::load(root)?;
    let index = env.project_index().unwrap();
    assert_eq!(index.assets().len(), 1);
    assert_eq!(index.by_guid(guid).unwrap().kind, FileKind::Yaml);
    assert_eq!(env.source_store().parsed_documents(), 0);
    assert_eq!(env.objects()?[0].path_id(), PathId(-1));
    assert_eq!(env.source_store().parsed_documents(), 1);
    let mut index = ProjectIndex::scan(root)?;
    fs::write(&meta, format!("guid: {}", Guid([11; 16]).to_hex()))?;
    index.update_path("scene.prefab.meta")?;
    assert!(index.by_guid(guid).is_none());
    assert!(index.by_guid(Guid([11; 16])).is_some());
    fs::remove_file(root.join("scene.prefab"))?;
    index.update_path("scene.prefab")?;
    assert_eq!(index.assets().len(), 0);
    Ok(())
}
#[test]
fn split_disk_and_archives() -> Result<()> {
    let data = fs::read(sample())?;
    let d = tempfile::tempdir()?;
    let (a, b) = data.split_at(8);
    fs::write(d.path().join("x.split0"), a)?;
    fs::write(d.path().join("x.split1"), b)?;
    let ids = Environment::load(d.path().join("x.split0"))?.objects()?;
    assert!(!ids.is_empty());
    for ext in ["zip", "apk"] {
        let path = d.path().join(format!("test.{ext}"));
        let mut z = zip::ZipWriter::new(fs::File::create(&path)?);
        for (key, value) in [
            ("ignored.bin", &[0u8; 1024][..]),
            ("inner/x.split1", b),
            ("inner/x.split0", a),
            ("other", data.as_slice()),
        ] {
            z.start_file(key, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(value)?;
        }
        drop(z.finish().unwrap());
        let env = Environment::load(&path)?;
        assert_eq!(env.sources().len(), 2);
        assert_eq!(env.objects()?.len(), ids.len() * 2);
        for id in env.objects()? {
            let loc = env.locator(id)?;
            assert_eq!(env.locate(&loc.to_string().parse()?)?, id);
        }
    }
    Ok(())
}
#[test]
fn real_container_and_zero_flag_resource() -> Result<()> {
    let env = Environment::load(sample())?;
    let view = env.snapshot();
    assert!(!view.find_by_container("*banner_?.png")?.is_empty());
    assert!(!view.find_by_container("*BANNER_?.PNG")?.is_empty());
    assert!(view.find_by_container(r"*banner_\?.png")?.is_empty());
    let containers = view.find_by_container("*")?;
    assert!(
        containers
            .iter()
            .any(|m| m.asset.is_some() && !m.preload.is_empty())
    );
    let b = env.sources()[0].bundle().unwrap();
    let (i, n) = b
        .nodes()
        .iter()
        .enumerate()
        .find(|(_, n)| n.flags == 0 && n.name.ends_with(".resS"))
        .unwrap();
    let id = env.objects()?[0];
    assert_eq!(
        view.read_stream_data(id, &format!("archive:/cab/{}", n.name), 3, 14)?,
        b.node_bytes(i)?[3..17]
    );
    assert!(view.read_stream_data(id, &n.name, u64::MAX, 2).is_err());
    Ok(())
}
#[test]
fn web_entries_and_locators() -> Result<()> {
    let data = opaque();
    let mut web = b"UnityWebData1.0\0".to_vec();
    let name = b"x.assets";
    let header = (web.len() + 16 + name.len()) as u32;
    for n in [header, header, data.len() as u32, name.len() as u32] {
        web.extend(n.to_le_bytes())
    }
    web.extend(name);
    web.extend(data);
    let mut env = Environment::new();
    env.load_bytes("test.web", web)?;
    env.set_schema_resolver(Some(Arc::new(Resolver(SchemaCoverage::Complete))));
    let id = env.objects()?[0];
    assert_eq!(
        env.snapshot().get_object(id)?.get("value"),
        Some(&UnityValue::Int(17))
    );
    for s in [
        "bok1|serialized|-|-5|3|a|b",
        "bok2|bundle|4|-7|1|x|3|a|b",
        "bok3|bundle|0|-3|1|x|a|3|雪",
    ] {
        let l = s.parse::<ObjectLocator>()?;
        assert_eq!(l.to_string().parse::<ObjectLocator>()?, l)
    }
    assert!("bok1|bundle|-|9|1|x".parse::<ObjectLocator>().is_err());
    assert!("bok1|serialized|-|9|1|雪".parse::<ObjectLocator>().is_err());
    Ok(())
}
#[cfg(feature = "write")]
#[test]
fn dependency_filter_and_promotion() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let main = dir.path().join("main.assets");
    let dep = dir.path().join("dep.assets");
    let file = binary::SerializedFile::from_bytes(opaque())?;
    let mut changes = binary::SerializedFileEdits::new();
    changes.add_external(binary::FileIdentifier {
        path: "dep.assets".into(),
        ..Default::default()
    });
    fs::write(&main, binary::SerializedFileWriter::save(&file, &changes)?)?;
    fs::write(&dep, opaque())?;
    let mut env = Environment::load(&main)?;
    let id = env.objects()?[0];
    assert_eq!(env.objects()?.len(), 1);
    assert_eq!(env.objects_with_dependencies(true)?.len(), 2);
    let peer = env.snapshot().resolve_pptr(id, PPtr::new(1, -42))?.unwrap();
    assert!(env.source(peer.source())?.is_dependency);
    env.load_file(dep)?;
    assert_eq!(env.objects()?.len(), 2);
    Ok(())
}

#[test]
fn png_header_is_not_a_version_13_serialized_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82];
    png.resize(512, 0);
    fs::write(dir.path().join("icon.png"), png)?;
    let env = Environment::load(dir.path())?;
    assert!(env.sources().is_empty());
    assert_eq!(
        env.project_index().unwrap().get("icon.png").unwrap().kind,
        FileKind::Other
    );
    Ok(())
}
#[cfg(feature = "mmap")]
#[test]
fn explicit_mmap_matches_owned_load() -> Result<()> {
    let mut env = Environment::new();
    // SAFETY: this checked-in sample is read-only for the lifetime of both views.
    unsafe {
        env.load_file_mmap(sample())?;
    }
    let owned = Environment::load(sample())?;
    assert_eq!(env.objects()?, owned.objects()?);
    assert_eq!(
        env.snapshot().find_by_container("*")?,
        owned.snapshot().find_by_container("*")?
    );
    Ok(())
}

#[test]
fn stream_falls_back_to_bounded_sibling_reads() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("main.assets");
    fs::write(&path, opaque())?;
    fs::write(dir.path().join("clip.resource"), b"012345")?;
    let env = Environment::load(path)?;
    let id = env.objects()?[0];
    assert_eq!(
        env.snapshot().read_stream_data(id, "clip.resource", 1, 3)?,
        b"123"
    );
    assert!(
        env.snapshot()
            .read_stream_data(id, "clip.resource", 4, 3)
            .is_err()
    );
    Ok(())
}

#[test]
fn legacy_raw_discovers_only_the_serialized_node() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("legacy.ab");
    let data = opaque();
    let mut raw = b"UnityRaw\0\0\0\0\x01".to_vec();
    raw.extend(b"3.5.0\x003.5.0f5\0");
    let header = (raw.len() + 24).next_multiple_of(4) as u32;
    let names = ["x.resS", "mainData"];
    let start = 4 + names.iter().map(|n| n.len() as u32 + 9).sum::<u32>();
    let size = start + 2 * data.len() as u32;
    for n in [header + size, header, 1, 1, size, size] {
        raw.extend(n.to_be_bytes());
    }
    raw.resize(header as usize, 0);
    raw.extend(2u32.to_be_bytes());
    for (i, name) in names.iter().enumerate() {
        raw.extend(name.as_bytes());
        raw.push(0);
        raw.extend((start + (i * data.len()) as u32).to_be_bytes());
        raw.extend((data.len() as u32).to_be_bytes());
    }
    raw.extend(&data);
    raw.extend(&data);
    fs::write(&path, raw)?;
    let env = Environment::load(path)?;
    let ids = env.objects()?;
    assert!(matches!(
        ids.as_slice(),
        [ObjectId::Binary {
            file_index: 1,
            path_id: PathId(-42),
            ..
        }]
    ));
    assert_eq!(
        env.snapshot()
            .read_stream_data(ids[0], "x.resS", 0, data.len() as u64)?,
        data
    );
    Ok(())
}

#[test]
fn archive_web_children_keep_their_own_parent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("web.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&path)?);
    for (name, byte) in [("one.web", 1), ("two.web", 2)] {
        let entries = [("shared.assets", opaque()), ("data.resS", vec![byte])];
        let mut web = b"UnityWebData1.0\0".to_vec();
        let mut pos = web.len() + 4 + entries.iter().map(|(n, _)| 12 + n.len()).sum::<usize>();
        web.extend((pos as u32).to_le_bytes());
        for (n, bytes) in &entries {
            for v in [pos, bytes.len(), n.len()] {
                web.extend((v as u32).to_le_bytes());
            }
            web.extend(n.as_bytes());
            pos += bytes.len();
        }
        for (_, bytes) in entries {
            web.extend(bytes);
        }
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&web)?;
    }
    drop(zip.finish().unwrap());
    let env = Environment::load(path)?;
    let ids = env.objects()?;
    assert_eq!(ids.len(), 2);
    assert_ne!(env.locator(ids[0])?, env.locator(ids[1])?);
    for id in ids {
        let loc = env.locator(id)?.to_string();
        assert_eq!(env.locate(&loc.parse()?)?, id);
        let expected = if loc.contains("one.web") { 1 } else { 2 };
        assert_eq!(
            env.snapshot().read_stream_data(id, "data.resS", 0, 1)?,
            [expected]
        );
    }
    Ok(())
}
