use super::*;

fn put(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn managed_dll() -> Vec<u8> {
    let mut strings = vec![0];
    let mut intern = |name: &str| {
        let offset = strings.len() as u16;
        strings.extend(name.as_bytes());
        strings.push(0);
        offset
    };
    let mut tables = vec![0; 24];
    tables[4] = 2;
    tables[7] = 1;
    tables[8..16].copy_from_slice(&((1u64 << 1) | (1 << 2) | (1 << 4) | (1 << 32)).to_le_bytes());
    for count in [1u32, 2, 2, 1] {
        tables.extend(count.to_le_bytes());
    }
    let mut row = |words: &[u16]| tables.extend(words.iter().flat_map(|word| word.to_le_bytes()));
    row(&[0, intern("MonoBehaviour"), intern("UnityEngine")]);
    for (name, first) in [("Player", 1), ("Enemy", 2)] {
        row(&[1, 0, intern(name), intern("Game"), 5, first, 1]);
    }
    for field in ["score", "damage"] {
        row(&[6, intern(field), 1]);
    }
    row(&[0, 0, 1, 0, 0, 0, 0, 0, 0, intern("Scripts"), 0]);
    let mut metadata = vec![0; 72];
    metadata[..4].copy_from_slice(b"BSJB");
    put(&mut metadata, 4, 0x10001);
    put(&mut metadata, 12, 4);
    metadata[16..18].copy_from_slice(b"v4");
    put(&mut metadata, 20, 3 << 16);
    for (offset, name, data) in [
        (24, "#~", tables),
        (36, "#Strings", strings),
        (56, "#Blob", vec![0, 2, 6, 8]),
    ] {
        let start = metadata.len();
        put(&mut metadata, offset, start as u32);
        put(&mut metadata, offset + 4, data.len() as u32);
        metadata[offset + 8..offset + 8 + name.len()].copy_from_slice(name.as_bytes());
        metadata.extend(data);
        metadata.resize(metadata.len().next_multiple_of(4), 0);
    }
    let mut file = vec![0; 512 + 72];
    file[..2].copy_from_slice(b"MZ");
    file[128..130].copy_from_slice(b"PE");
    file[376..381].copy_from_slice(b".data");
    for (offset, value) in [
        (60, 128),
        (132, 0x1014c),
        (148, 0x210200e0),
        (152, 0x10b),
        (184, 4096),
        (188, 512),
        (208, 8192),
        (212, 512),
        (244, 16),
        (360, 4096),
        (364, 72),
        (384, 512),
        (388, 4096),
        (392, 512),
        (396, 512),
        (412, 0xc0000040),
        (512, 72),
        (520, 4096 + 72),
        (524, metadata.len() as u32),
    ] {
        put(&mut file, offset, value);
    }
    file.extend(metadata);
    file.resize(1024, 0);
    file
}

#[test]
fn managed_dump_resolves_only_the_matching_mono_script() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("Scripts.dll"), managed_dll()).unwrap();
    let script = |name: &[u8]| [sized(b"Scripts.dll"), sized(b"Game"), sized(name)].concat();
    let behaviour = |script_id: i64, value: i32| {
        let mut bytes = vec![0; 20];
        bytes.extend(script_id.to_le_bytes());
        bytes.extend([0; 4]);
        bytes.extend(value.to_le_bytes());
        bytes
    };
    let path = asset_fixture(
        dir.path(),
        &[
            (115, script(b"Player")),
            (115, script(b"Enemy")),
            (114, behaviour(-42, 11)),
            (114, behaviour(-41, 22)),
        ],
        &[-42, -41],
    );
    let registry = dir.path().join("scripts.json");
    let mono = dir.path().join("mono.json");
    fs::write(
        &mono,
        serde_json::json!({"schema":2,"entries":[{"class_id":115,"type_tree":{"nodes":[
            {"type_name":"MonoScript","name":"Base"},
            {"type_name":"string","name":"m_AssemblyName","level":1,"meta_flags":16384},
            {"type_name":"string","name":"m_Namespace","level":1,"meta_flags":16384},
            {"type_name":"string","name":"m_ClassName","level":1,"meta_flags":16384}
        ]}}]})
        .to_string(),
    )
    .unwrap();
    run(
        "dump-typetree-registry",
        &path,
        &[
            "--managed-dir",
            name(dir.path()),
            "--no-builtin-tpk",
            "-o",
            name(&registry),
        ],
    );
    let dump = json(&fs::read_to_string(&registry).unwrap());
    let entries = dump["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    for entry in entries {
        assert_eq!(entry["assembly"], "Scripts");
        assert_eq!(entry["unity_version"], "2020.3.0f1");
        assert_eq!(entry["coverage"], "Complete");
    }
    for (id, field, other, value) in [
        ("-40", "score", "damage", 11),
        ("-39", "damage", "score", 22),
    ] {
        let object = json(&run(
            "inspect-object",
            &path,
            &[
                "--no-builtin-tpk",
                "--typetree-registry",
                name(&registry),
                "--typetree-registry",
                name(&mono),
                "--json",
                "--strict",
                "--path-id",
                id,
            ],
        ));
        assert_eq!(object["properties"][field], value);
        assert!(object["properties"].get(other).is_none());
    }
    let explicit = dir.path().join("explicit.json");
    run(
        "dump-typetree-registry",
        &path,
        &[
            "--managed-dir",
            name(dir.path()),
            "--unity-version",
            "2022.3.0f1",
            "-o",
            name(&explicit),
        ],
    );
    assert_eq!(
        json(&fs::read_to_string(explicit).unwrap())["entries"][0]["unity_version"],
        "2022.3.0f1"
    );
}
