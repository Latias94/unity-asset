use super::*;
use serde_json::json;

fn entry(id: i32, class: &str, fields: &[(u8, &str, &str)]) -> Value {
    let mut nodes = vec![json!({"type_name":class, "name":"Base"})];
    for &(level, ty, name) in fields {
        nodes.push(
            json!({"level":level,"type_name":ty,"name":name,"type_flags":u8::from(ty == "Array")}),
        );
    }
    json!({"class_id":id,"type_tree":{"nodes":nodes}})
}

#[test]
fn unsupported_vorbis_keeps_bank() {
    let dir = tempdir().unwrap();
    let mut bank = b"FSB5".to_vec();
    for value in [1u32, 1, 16, 0, 3, 15] {
        bank.extend(value.to_le_bytes());
    }
    bank.resize(60, 0);
    bank.extend(((256u64 << 34) | 17).to_le_bytes());
    bank.extend(((11u32 << 25) | 8).to_le_bytes());
    bank.extend([0, 0, 0, 0, 4, 0, 0]);
    let path = asset_fixture(dir.path(), &[(83, sized(&bank))], &[]);
    let registry = dir.path().join("audio.json");
    let audio = entry(83, "AudioClip", &[(1, "TypelessData", "m_AudioData")]);
    fs::write(&registry, json!({"schema":2,"entries":[audio]}).to_string()).unwrap();
    for format in ["ogg", "wav"] {
        let out = dir.path().join(format);
        run(
            "export",
            &path,
            &[
                "--decode",
                "--audio-format",
                format,
                "--typetree-registry",
                name(&registry),
                "-o",
                name(&out),
            ],
        );
        let row = &report(&out)[0];
        assert_eq!(row["status"], "extracted_container");
        assert_eq!(output(row).extension().unwrap(), "fsb");
        assert_eq!(fs::read(output(row)).unwrap(), bank);
    }
}

#[test]
fn unbound_renderer_fails_dry_run() {
    let dir = tempdir().unwrap();
    let path = asset_fixture(dir.path(), &[(23, vec![0; 12])], &[]);
    let registry = dir.path().join("renderer.json");
    let renderer = entry(
        23,
        "MeshRenderer",
        &[
            (1, "PPtr<GameObject>", "m_GameObject"),
            (2, "int", "m_FileID"),
            (2, "SInt64", "m_PathID"),
        ],
    );
    fs::write(
        &registry,
        json!({"schema":2,"entries":[renderer]}).to_string(),
    )
    .unwrap();
    let out = dir.path().join("out");
    let result = invoke(
        "export",
        &path,
        &[
            "--dry-run",
            "--decode",
            "--typetree-registry",
            name(&registry),
            "-o",
            name(&out),
        ],
    );
    assert!(!result.status.success());
    let row = json(&String::from_utf8(result.stdout).unwrap());
    assert_eq!(row["status"], "decode_error");
    assert!(row["reason"].as_str().unwrap().contains("GameObject"));
    assert!(!out.exists());
}

fn pointer(id: i64) -> Vec<u8> {
    [0i32.to_le_bytes().as_slice(), &id.to_le_bytes()].concat()
}

#[test]
fn renderer_plans_auxiliaries_and_tracks_texture_stream() {
    let dir = tempdir().unwrap();
    let out = dir.path().join("out");
    let stream = dir.path().join("pixels.resS");
    fs::write(&stream, [255, 0, 0, 255]).unwrap();
    let renderer = [pointer(-41), 1i32.to_le_bytes().to_vec(), pointer(-40)].concat();
    let material = [1i32.to_le_bytes().to_vec(), pointer(-39)].concat();
    let mut texture = [1i32, 1, 4, 0, 4]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect::<Vec<_>>();
    texture.extend(sized(b"pixels.resS"));
    let path = asset_fixture(
        dir.path(),
        &[
            (137, renderer),
            (43, vec![0; 4]),
            (21, material),
            (28, texture),
        ],
        &[],
    );
    let entries = [
        entry(
            137,
            "SkinnedMeshRenderer",
            &[
                (1, "PPtr<Mesh>", "m_Mesh"),
                (2, "int", "m_FileID"),
                (2, "SInt64", "m_PathID"),
                (1, "vector", "m_Materials"),
                (2, "Array", "Array"),
                (3, "int", "size"),
                (3, "PPtr<Material>", "data"),
                (4, "int", "m_FileID"),
                (4, "SInt64", "m_PathID"),
            ],
        ),
        entry(
            43,
            "Mesh",
            &[
                (1, "VertexData", "m_VertexData"),
                (2, "int", "m_VertexCount"),
            ],
        ),
        entry(
            21,
            "Material",
            &[
                (1, "Properties", "m_SavedProperties"),
                (2, "vector", "m_TexEnvs"),
                (3, "Array", "Array"),
                (4, "int", "size"),
                (4, "pair", "data"),
                (5, "Env", "_MainTex"),
                (6, "PPtr<Texture>", "m_Texture"),
                (7, "int", "m_FileID"),
                (7, "SInt64", "m_PathID"),
            ],
        ),
        entry(
            28,
            "Texture2D",
            &[
                (1, "int", "m_Width"),
                (1, "int", "m_Height"),
                (1, "int", "m_TextureFormat"),
                (1, "StreamingInfo", "m_StreamData"),
                (2, "int", "offset"),
                (2, "int", "size"),
                (2, "string", "path"),
            ],
        ),
    ];
    let registry = dir.path().join("registry.json");
    fs::write(&registry, json!({"schema":2,"entries":entries}).to_string()).unwrap();
    let mut args = vec![
        "--decode",
        "--class-id",
        "137",
        "--typetree-registry",
        name(&registry),
        "-o",
        name(&out),
        "--dry-run",
    ];
    let planned = json(&run("export", &path, &args));
    assert!(!out.exists());
    args.pop();
    run("export", &path, &args);
    let row = &report(&out)[0];
    assert_eq!(planned, *row);
    assert_eq!(row["streams"].as_object().unwrap().len(), 1);
    let related = row["related"].as_array().unwrap();
    assert_eq!(related.len(), 2);
    let mtl = Path::new(related[0].as_str().unwrap());
    let png = Path::new(related[1].as_str().unwrap());
    let original = fs::read(png).unwrap();
    let manifest = out.join("manifest.jsonl");
    let saved = fs::read(&manifest).unwrap();
    args.extend(["--resume", name(&manifest)]);
    for file in [mtl, png] {
        let bytes = fs::read(file).unwrap();
        args.extend(["--manifest", name(file)]);
        let result = invoke("export", &path, &args);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("collides"));
        assert_eq!(fs::read(file).unwrap(), bytes);
        args.truncate(args.len() - 2);
    }
    assert_eq!(fs::read(&manifest).unwrap(), saved);
    fs::write(&stream, [0, 0, 255, 255]).unwrap();
    run("export", &path, &args);
    assert_ne!(original, fs::read(png).unwrap());
    assert_ne!(row["streams"], report(&out)[0]["streams"]);
    fs::write(&stream, [0]).unwrap();
    args.push("--dry-run");
    let failed = invoke("export", &path, &args);
    assert!(!failed.status.success());
    assert_eq!(
        json(&String::from_utf8(failed.stdout).unwrap())["status"],
        "decode_error"
    );
}
