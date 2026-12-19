use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::tempdir;
use unity_asset_binary::AssetBundle;

#[cfg(feature = "decode")]
mod media;
mod scripts;

fn samples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/samples")
}
fn invoke(cmd: &str, path: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_unity-asset"))
        .arg(cmd)
        .arg(path)
        .args(args)
        .output()
        .unwrap()
}
fn run(cmd: &str, path: &Path, args: &[&str]) -> String {
    let result = invoke(cmd, path, args);
    assert!(
        result.status.success(),
        "{cmd} {args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}
fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}
fn name(p: &Path) -> &str {
    p.to_str().unwrap()
}
fn report(out: &Path) -> Vec<Value> {
    fs::read_to_string(out.join("manifest.jsonl"))
        .unwrap()
        .lines()
        .map(json)
        .collect()
}
fn output(row: &Value) -> &Path {
    Path::new(row["output"].as_str().unwrap())
}
const PREFAB: &str = "%YAML 1.1\r\n%TAG !u! tag:unity3d.com,2011:\r\n--- !u!1 &-7\r\nGameObject:\r\n  m_Name: Old # keep\r\n--- !u!4 &2 stripped\r\nTransform:\r\n  m_GameObject: {fileID: -7} # link\r\n";

#[test]
fn yaml_summary_json_and_strict_flags() {
    let d = tempdir().unwrap();
    let p = d.path().join("a.prefab");
    fs::write(&p, PREFAB).unwrap();
    assert!(run("parse-yaml", &p, &[]).contains("2 objects"));
    let doc = json(&run("parse-yaml", &p, &["--format", "json"]));
    assert_eq!(doc["objects"][0]["anchor"], -7);
    assert_eq!(doc["objects"][1]["stripped"], true);
    let sub = d.path().join("sub");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("b.unity"), PREFAB).unwrap();
    let docs = json(&run(
        "parse-yaml",
        d.path(),
        &["--format", "json", "--jobs", "0"],
    ));
    assert_eq!(docs.as_array().unwrap().len(), 2);
    assert!(
        !invoke("parse-yaml", &p, &["--format", "debug"])
            .status
            .success()
    );
    assert!(
        !invoke("stats", &samples(), &["--kind", "typo"])
            .status
            .success()
    );
}
#[test]
fn stdout_broken_pipe_returns_an_error_without_panicking() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("scene.prefab");
    fs::write(&input, PREFAB).unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = Command::new(env!("CARGO_BIN_EXE_unity-asset"))
        .arg("parse-yaml")
        .arg(input)
        .stdout(writer)
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("stdout"), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
}

#[test]
fn graph_limits_exclude_omitted_nodes_and_write_diagnostics_to_file() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("scene.prefab");
    let output = dir.path().join("graph.json");
    fs::write(
        &input,
        format!("{PREFAB}  missing: {{fileID: -99}}\r\n  null: {{fileID: 0}}\r\n"),
    )
    .unwrap();
    fs::write(&output, "old contents").unwrap();
    for (flag, value, limit) in [("--max-depth", "0", "depth"), ("--max-nodes", "1", "nodes")] {
        let stdout = run(
            "graph",
            &input,
            &[
                "--format",
                "json",
                "--path-id",
                "2",
                flag,
                value,
                "--diagnostics",
                "--output",
                name(&output),
            ],
        );
        assert!(stdout.is_empty());
        let graph = json(&fs::read_to_string(&output).unwrap());
        assert_eq!(graph["nodes"].as_array().unwrap().len(), 1);
        assert_eq!(graph["nodes"][0]["id"]["Yaml"]["anchor"], 2);
        assert_eq!(graph["edges"], serde_json::json!([]));
        assert_eq!(graph["traversal"]["truncated"], true);
        assert!(graph["traversal"]["limit"].get(limit).is_some());
        assert_eq!(graph["diagnostics"]["counts"]["resolved"], 1);
        assert_eq!(graph["diagnostics"]["counts"]["null"], 1);
        assert_eq!(graph["diagnostics"]["issues"][0]["resolution"], "missing");
    }
}
#[test]
fn surgical_edit_keeps_crlf_comments_and_stripped_object() {
    let d = tempdir().unwrap();
    let p = d.path().join("a.prefab");
    fs::write(&p, PREFAB).unwrap();
    let out = d.path().join("b.prefab");
    let args = [
        "--anchor",
        "-7",
        "--field",
        "m_Name",
        "--value",
        "New",
        "-o",
        name(&out),
    ];
    run("edit-yaml", &p, &args);
    assert_eq!(fs::read_to_string(&p).unwrap(), PREFAB);
    let expected = PREFAB.replace("Old", "New");
    assert_eq!(fs::read_to_string(&out).unwrap(), expected);
    let mut args = args[..6].to_vec();
    args.push("--in-place");
    args.push("--dry-run");
    run("edit-yaml", &p, &args);
    assert_eq!(fs::read_to_string(&p).unwrap(), PREFAB);
    args.pop();
    run("edit-yaml", &p, &args);
    assert_eq!(fs::read_to_string(&p).unwrap(), expected);
}
#[test]
fn lists_streams_and_signed_stats() {
    for (file, ext) in [("banner_1", ".resS"), ("char_118_yuki.ab", ".resource")] {
        let s = run("list-bundle", &samples().join(file), &[]);
        assert!(
            s.lines().any(|l| l.contains("CAB-")
                && l.contains("flags=4")
                && l.contains("SerializedFile"))
        );
        assert!(s.lines().any(|l| l.contains(ext)
            && l.contains("flags=0")
            && l.contains("offset=")
            && l.contains("size=")));
    }
    let stats = json(&run("stats", &samples(), &["--json", "--jobs", "0"]));
    assert_eq!(stats["bundles"], 4);
    assert_eq!(stats["resources"], 4);
    assert_eq!(stats["serialized_versions"]["17"], 4);
    let stats = json(&run(
        "stats-pathid",
        &samples(),
        &["--json", "--check-duplicates"],
    ));
    let ids = &stats["path_ids"];
    assert_eq!(ids["negative"], 29);
    assert_eq!(ids["positive"], 24);
    assert_eq!(ids["min"], -9222691446010724640i64);
}
#[test]
fn lookup_registry_and_graph() {
    let p = samples().join("banner_1");
    let hits = json(&run(
        "find-object",
        &p,
        &["--pattern", "*banner_1.png", "--json"],
    ));
    assert_eq!(hits[0]["preload"].as_array().unwrap().len(), 2);
    let objects = json(&run("list-objects", &p, &["--class-id", "28", "--json"]));
    let key = objects[0]["key"].as_str().unwrap();
    let id = objects[0]["path_id"].to_string();
    let obj = json(&run(
        "inspect-object",
        &p,
        &["--key", key, "--strict", "--json"],
    ));
    assert_eq!(obj["properties"]["m_Width"], 492);
    let dir = tempdir().unwrap();
    let registry = dir.path().join("trees.json");
    run("dump-typetree-registry", &p, &["-o", name(&registry)]);
    assert_eq!(
        json(&run(
            "inspect-object",
            &p,
            &[
                "--path-id",
                &id,
                "--typetree-registry",
                name(&registry),
                "--json"
            ]
        )),
        obj
    );
    let graph = json(&run("scan-pptr", &p, &["--format", "json"]));
    assert_eq!(graph["nodes"].as_array().unwrap().len(), 3);
    assert!(!graph["edges"].as_array().unwrap().is_empty());
    assert!(run("deps", &p, &["--path-id", "1", "--format", "dot"]).contains(" -> "));
    assert!(run("project-graph", &samples(), &[]).contains("nodes=53"));
}
#[test]
fn repack_preserves_all_node_bytes() {
    let dir = tempdir().unwrap();
    let input = samples().join("banner_1");
    let out = dir.path().join("packed.ab");
    let original = AssetBundle::from_bytes(fs::read(&input).unwrap()).unwrap();
    run("repack", &input, &["--dry-run", "-o", name(&out)]);
    assert!(!out.exists());
    for packer in ["none", "lz4", "lz4hc", "lzma", "original"] {
        run(
            "repack",
            &input,
            &["--packer", packer, "--verify", "-o", name(&out)],
        );
        let b = AssetBundle::from_bytes(fs::read(&out).unwrap()).unwrap();
        assert_eq!(b.nodes().len(), 2);
        assert_eq!(b.nodes()[1].flags, 0);
        for (i, n) in b.nodes().iter().enumerate() {
            assert_eq!(n.name, original.nodes()[i].name);
            assert_eq!(n.flags, original.nodes()[i].flags);
            assert_eq!(b.node_bytes(i).unwrap(), original.node_bytes(i).unwrap())
        }
    }
}
#[test]
fn raw_export_and_resume_are_collision_free() {
    let dir = tempdir().unwrap();
    let out = dir.path();
    let manifest = out.join("manifest.jsonl");
    run("export", &samples(), &["-o", name(out), "--jobs", "0"]);
    let rows = report(out);
    assert_eq!(rows.len(), 53);
    let mut seen = HashSet::new();
    for row in &rows {
        let p = output(row);
        assert!(seen.insert(name(p).to_lowercase()));
        assert_eq!(p.extension().unwrap(), "bin");
        assert!(p.metadata().unwrap().len() > 0);
        assert_eq!(row["status"], "raw");
    }
    let missing = output(&rows[0]);
    let bytes = fs::read(missing).unwrap();
    fs::remove_file(missing).unwrap();
    run(
        "export",
        &samples(),
        &["-o", name(out), "--resume", name(&manifest)],
    );
    assert_eq!(fs::read(missing).unwrap(), bytes);
    assert_eq!(report(out), rows);
}
#[test]
fn invalid_input_and_retry() {
    let d = tempdir().unwrap();
    let bad = d.path().join("bad.ab");
    let out = d.path().join("out");
    let args = ["-o", name(&out)];
    assert!(!invoke("export", &bad, &args).status.success());
    fs::write(&bad, b"bad").unwrap();
    assert!(!invoke("export", &bad, &args).status.success());
    run("export", &bad, &["-o", name(&out), "--continue-on-error"]);
    let rows = report(&out);
    assert_eq!(rows[0]["status"], "source_error");
    assert!(rows[0]["reason"].as_str().unwrap().contains("unrecognized"));
    fs::copy(samples().join("banner_1"), &bad).unwrap();
    run(
        "export",
        &bad,
        &[
            "-o",
            name(&out),
            "--retry-failed-from",
            name(&out.join("manifest.jsonl")),
        ],
    );
    let retried = report(&out);
    assert_eq!(retried.len(), 3);
    assert_ne!(retried[0]["fingerprint"], rows[0]["fingerprint"]);
}
#[test]
fn webfile_preserves_dotted_entries_and_nested_objects() {
    use unity_asset_binary::{WebFile, WebFileEdits, WebFilePacker, WebFileWriter};
    let web = WebFile::from_bytes(b"UnityWebData1.0\0\x14\0\0\0".to_vec()).unwrap();
    let mut edits = WebFileEdits::new();
    edits.add("foo.png_123", vec![1]);
    edits.add("foo.png_456", vec![2]);
    edits.add("bundle", fs::read(samples().join("banner_1")).unwrap());
    let d = tempdir().unwrap();
    let path = d.path().join("web.data");
    fs::write(
        &path,
        WebFileWriter::save(&web, &edits, WebFilePacker::Gzip, None).unwrap(),
    )
    .unwrap();
    run(
        "export",
        &path,
        &["-o", name(d.path().join("out").as_path())],
    );
    let rows = report(&d.path().join("out"));
    assert_eq!(rows.len(), 5);
    for (i, n) in ["foo.png_123", "foo.png_456"].iter().enumerate() {
        let p = output(&rows[i]);
        assert!(name(p).contains(n));
        assert_eq!(fs::read(p).unwrap(), [i as u8 + 1])
    }
}
#[cfg(not(feature = "decode"))]
#[test]
fn missing_feature_explains_rebuild() {
    let dir = tempdir().unwrap();
    let result = invoke("export", &samples(), &["--decode", "-o", name(dir.path())]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("--features decode"));
}
#[cfg(feature = "decode")]
#[test]
fn decoded_media_matches_real_samples() {
    let d = tempdir().unwrap();
    run("export", &samples(), &["--decode", "-o", name(d.path())]);
    let rows = report(d.path());
    assert_eq!(rows.len(), 53);
    let mut atlas = 0;
    let mut banks = 0;
    let mut mesh = 0;
    let mut banner = 0;
    let mut seen = HashSet::new();
    for r in rows {
        let p = output(&r);
        assert!(seen.insert(name(p).to_lowercase()));
        let bytes = fs::read(p).unwrap();
        let ext = p.extension().unwrap();
        assert_ne!(ext, "ogg");
        match r["class_id"].as_i64().unwrap() {
            28 | 213 => {
                assert_eq!(ext, "png");
                assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
                assert_eq!(r["status"], "decoded");
                if name(p).contains("banner_1") {
                    banner += 1
                }
                if name(p).contains("atlas_test") && r["class_id"] == 213 {
                    atlas += 1
                }
                if name(p).contains("xinzexi_2_n_tex") && r["class_id"] == 213 {
                    assert_eq!(&bytes[16..20], &2038u32.to_be_bytes())
                }
            }
            43 => {
                mesh += 1;
                assert!(name(p).contains("xinzexi_2_n_tex"));
                assert_eq!(ext, "obj");
                let obj = String::from_utf8(bytes).unwrap();
                assert_eq!(obj.lines().filter(|l| l.starts_with("v ")).count(), 724);
                assert_eq!(obj.lines().filter(|l| l.starts_with("f ")).count(), 362)
            }
            83 => {
                banks += 1;
                assert!(name(p).contains("char_118_yuki.ab"));
                assert_eq!(ext, "wav");
                assert_eq!(r["status"], "decoded");
                assert_eq!(&bytes[..4], b"RIFF");
                assert_eq!(&bytes[8..12], b"WAVE");
                assert!(bytes[44..].iter().any(|&sample| sample != 0));
            }
            _ => assert_eq!(r["status"], "not_applicable"),
        }
    }
    assert_eq!((banner, atlas, mesh, banks), (2, 7, 1, 35));
}

// A stripped v17 TextAsset. The tiny external tree also exercises decoding when
// metadata contains no embedded schema and the script contains arbitrary bytes.
fn text_fixture(dir: &Path) -> (PathBuf, PathBuf) {
    let path = asset_fixture(dir, &[(49, b"\x03\0\0\0old\0".to_vec())], &[]);
    let registry = dir.join("text.json");
    fs::write(&registry,serde_json::json!({"schema":2,"entries":[{"class_id":49,"type_tree":{"nodes":[
        {"type_name":"TextAsset","name":"Base"}, {"type_name":"string","name":"m_Script","level":1}
    ]}}]}).to_string()).unwrap();
    (path, registry)
}
#[test]
fn edit_text_script_in_file_and_bundle() {
    use unity_asset_binary::{BundleEdits, BundleWriter};
    let d = tempdir().unwrap();
    let (path, registry) = text_fixture(d.path());
    let out = d.path().join("edited.assets");
    run(
        "edit-text-asset",
        &path,
        &[
            "--path-id",
            "-42",
            "--text",
            "new payload",
            "--verify",
            "--typetree-registry",
            name(&registry),
            "-o",
            name(&out),
        ],
    );
    let obj = json(&run(
        "inspect-object",
        &out,
        &[
            "--strict",
            "--json",
            "--typetree-registry",
            name(&registry),
            "--path-id",
            "-42",
        ],
    ));
    assert_eq!(obj["properties"]["m_Script"], "new payload");
    let b = AssetBundle::from_bytes(fs::read(samples().join("banner_1")).unwrap()).unwrap();
    let mut edits = BundleEdits::new();
    edits.replace_file_bytes(&b.nodes()[0].name, fs::read(path).unwrap());
    let bundle = d.path().join("text.ab");
    fs::write(
        &bundle,
        BundleWriter::save(&b, &edits, Default::default()).unwrap(),
    )
    .unwrap();
    let raw = d.path().join("binary");
    fs::write(&raw, [0xff, 0, 0xfe]).unwrap();
    let packed = d.path().join("packed.ab");
    run(
        "edit-text-asset",
        &bundle,
        &[
            "--path-id",
            "-42",
            "--from-file",
            name(&raw),
            "--verify",
            "--packer",
            "lz4hc",
            "--typetree-registry",
            name(&registry),
            "-o",
            name(&packed),
        ],
    );
    let edited = AssetBundle::from_bytes(fs::read(&packed).unwrap()).unwrap();
    assert_eq!(edited.node_bytes(1).unwrap(), b.node_bytes(1).unwrap());
    #[cfg(feature = "decode")]
    for (file, ext, expected) in [
        (&out, "txt", b"new payload".as_slice()),
        (&packed, "bytes", &[0xff, 0, 0xfe]),
    ] {
        let target = d.path().join(ext);
        run(
            "export",
            file,
            &[
                "--decode",
                "--typetree-registry",
                name(&registry),
                "-o",
                name(&target),
            ],
        );
        let rows = report(&target);
        let p = output(&rows[0]);
        assert_eq!(p.extension().unwrap(), ext);
        assert_eq!(fs::read(p).unwrap(), expected);
    }
}
#[cfg(feature = "decode")]
#[test]
fn missing_stream_is_a_decode_error_and_can_be_retried() {
    let d = tempdir().unwrap();
    let b = AssetBundle::from_bytes(fs::read(samples().join("banner_1")).unwrap()).unwrap();
    let path = d.path().join(&b.nodes()[0].name);
    fs::write(&path, b.node_bytes(0).unwrap()).unwrap();
    let out = d.path().join("out");
    let manifest = out.join("manifest.jsonl");
    assert!(
        !invoke("export", &path, &["--decode", "-o", name(&out)])
            .status
            .success()
    );
    let rows = report(&out);
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows.iter()
            .filter(|r| r["status"] == "decode_error" && !r["reason"].as_str().unwrap().is_empty())
            .count(),
        2
    );
    assert_eq!(
        rows.iter()
            .filter(|r| r["status"] == "not_applicable")
            .count(),
        1
    );
    fs::write(d.path().join(&b.nodes()[1].name), b.node_bytes(1).unwrap()).unwrap();
    run(
        "export",
        &path,
        &[
            "--decode",
            "-o",
            name(&out),
            "--retry-failed-from",
            name(&manifest),
        ],
    );
    let rows = report(&out);
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|r| r["status"] == "decoded" && output(r).is_file())
    );
}

#[test]
fn recursive_binary_commands_include_ignored_bundles_and_skip_png() {
    let d = tempdir().unwrap();
    let root = d.path().join("Builds");
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join(".git")).unwrap();
    fs::write(root.join(".git/invalid.ab"), b"bad").unwrap();
    fs::write(root.join(".gitignore"), "*.ab\n").unwrap();
    fs::copy(samples().join("banner_1"), root.join("banner.ab")).unwrap();
    // A complete 1x1 PNG, including its IHDR length of 13.
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4,
        0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5,
        1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    fs::write(root.join("image.png"), png).unwrap();
    for cmd in ["stats", "stats-pathid"] {
        let result = json(&run(cmd, &root, &["--json"]));
        assert_eq!(result["files"], 1);
        assert_eq!(result["bundles"], 1);
    }
    let out = d.path().join("out");
    run("export", &root, &["-o", name(&out)]);
    assert_eq!(report(&out).len(), 3);
}

#[test]
fn yaml_modes_agree_on_empty_key_and_reject_binary() {
    let d = tempdir().unwrap();
    let p = d.path().join("a.asset");
    let out = d.path().join("out.asset");
    let text =
        "--- !u!114 &1\nMonoBehaviour:\n  defines:\n    \"\": Old # keep\n    Android: Other\n";
    fs::write(&p, text).unwrap();
    let mut args = vec![
        "--anchor",
        "1",
        "--field",
        "defines.",
        "--value",
        "New",
        "-o",
        name(&out),
    ];
    run("edit-yaml", &p, &args);
    args.truncate(6);
    args.extend(["--in-place", "--dry-run"]);
    let preview = run("edit-yaml", &p, &args);
    let mut dry_only = args[..6].to_vec();
    dry_only.push("--dry-run");
    assert_eq!(preview, run("edit-yaml", &p, &dry_only));
    assert_eq!(preview, text.replace("Old", "New"));
    assert_eq!(fs::read(&out).unwrap(), preview.as_bytes());
    assert_eq!(fs::read(&p).unwrap(), text.as_bytes());
    args.pop();
    run("edit-yaml", &p, &args);
    assert_eq!(fs::read(&p).unwrap(), preview.as_bytes());
    assert!(!invoke("edit-yaml", d.path(), &args).status.success());
    let bundle = fs::read(samples().join("banner_1")).unwrap();
    let serialized = AssetBundle::from_bytes(bundle.clone())
        .unwrap()
        .node_bytes(0)
        .unwrap();
    for bytes in [bundle, serialized] {
        fs::write(&p, &bytes).unwrap();
        let result = invoke(
            "edit-yaml",
            &p,
            &[
                "--anchor",
                "-3875358842991402074",
                "--field",
                "m_Name",
                "--value",
                "Changed",
                "--in-place",
            ],
        );
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("expected YAML"));
        assert_eq!(fs::read(&p).unwrap(), bytes);
    }
}

#[test]
fn recursive_repack_rejects_nested_output_before_writing() {
    let d = tempdir().unwrap();
    let out = d.path().join("out");
    fs::create_dir(&out).unwrap();
    let a = d.path().join("a.ab");
    let b = out.join("a.ab");
    fs::copy(samples().join("banner_1"), &a).unwrap();
    fs::copy(samples().join("char_118_yuki.ab"), &b).unwrap();
    let original = [fs::read(&a).unwrap(), fs::read(&b).unwrap()];
    for target in [&out, d.path()] {
        assert!(
            !invoke("repack", d.path(), &["-o", name(target), "--verify"])
                .status
                .success()
        );
        assert_eq!([fs::read(&a).unwrap(), fs::read(&b).unwrap()], original);
    }
    assert!(!out.join("out").exists());
}

#[test]
fn manifest_preflight_protects_existing_outputs_before_resume_or_overwrite() {
    let d = tempdir().unwrap();
    let input = samples().join("banner_1");
    let out = d.path();
    run("export", &input, &["-o", name(out)]);
    let rows = report(out);
    let first = output(&rows[0]);
    let last = output(rows.last().unwrap());
    fs::remove_file(first).unwrap();
    fs::write(last, b"protected").unwrap();
    let manifest = out.join("manifest.jsonl");
    let mut args = vec!["-o", name(out), "--manifest", name(last), "--overwrite"];
    for _ in 0..2 {
        let result = invoke("export", &input, &args);
        assert!(!result.status.success());
        assert!(!first.exists());
        assert_eq!(fs::read(last).unwrap(), b"protected");
        args.extend(["--resume", name(&manifest)]);
    }
}

#[test]
fn retry_reports_disappeared_sources_and_objects() {
    let d = tempdir().unwrap();
    let input = d.path().join("input");
    fs::create_dir(&input).unwrap();
    let p = input.join("a.ab");
    fs::copy(samples().join("banner_1"), &p).unwrap();
    let out = d.path().join("out");
    run("export", &input, &["-o", name(&out)]);
    let mut row = report(&out).remove(0);
    row["status"] = "decode_error".into();
    row["key"] = "lost-object".into();
    let retry = d.path().join("retry.jsonl");
    fs::write(&retry, row.to_string()).unwrap();
    for _ in 0..2 {
        assert!(
            !invoke(
                "export",
                &input,
                &["-o", name(&out), "--retry-failed-from", name(&retry)]
            )
            .status
            .success()
        );
        let rows = report(&out);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["key"], "lost-object");
        assert_eq!(rows[0]["status"], "source_error");
        assert!(rows[0]["reason"].as_str().unwrap().contains("not found"));
        if p.exists() {
            fs::remove_file(&p).unwrap();
        }
    }
}

#[cfg(feature = "decode")]
#[test]
fn resume_refreshes_pixels_when_only_stream_changes() {
    let d = tempdir().unwrap();
    let b = AssetBundle::from_bytes(fs::read(samples().join("banner_1")).unwrap()).unwrap();
    let p = d.path().join("main.assets");
    let stream = d.path().join(&b.nodes()[1].name);
    fs::write(&p, b.node_bytes(0).unwrap()).unwrap();
    let data = b.node_bytes(1).unwrap();
    fs::write(&stream, &data).unwrap();
    let out = d.path().join("out");
    let manifest = out.join("manifest.jsonl");
    let mut args = vec!["-o", name(&out), "--decode", "--class-id", "28"];
    run("export", &p, &args);
    let before = report(&out).remove(0);
    let image = fs::read(output(&before)).unwrap();
    fs::write(&stream, vec![0; data.len()]).unwrap();
    args.extend(["--resume", name(&manifest)]);
    run("export", &p, &args);
    let after = report(&out).remove(0);
    assert_eq!(after["fingerprint"], before["fingerprint"]);
    assert_ne!(after["streams"], before["streams"]);
    let fresh = fs::read(output(&after)).unwrap();
    assert_ne!(image, fresh);
    let check = d.path().join("clean");
    run(
        "export",
        &p,
        &["-o", name(&check), "--decode", "--class-id", "28"],
    );
    assert_eq!(fresh, fs::read(output(&report(&check)[0])).unwrap());
}

#[test]
fn resume_invalidates_on_registry_and_sibling_replacement() {
    use unity_asset_binary::{
        FileIdentifier, SerializedFile, SerializedFileEdits, SerializedFileWriter,
    };
    let d = tempdir().unwrap();
    let (path, registry) = text_fixture(d.path());
    let sibling = d.path().join("other.assets");
    fs::copy(&path, &sibling).unwrap();
    let file = SerializedFile::from_bytes(fs::read(&path).unwrap()).unwrap();
    let mut edits = SerializedFileEdits::new();
    edits.add_external(FileIdentifier {
        path: "other.assets".into(),
        ..Default::default()
    });
    fs::write(&path, SerializedFileWriter::save(&file, &edits).unwrap()).unwrap();
    let out = d.path().join("out");
    let manifest = out.join("manifest.jsonl");
    let mut args = vec!["-o", name(&out), "--typetree-registry", name(&registry)];
    run("export", &path, &args);
    let rows = report(&out);
    let artifact = output(&rows[0]);
    let expected = fs::read(artifact).unwrap();
    args.extend(["--resume", name(&manifest)]);
    for file in [registry.as_path(), sibling.as_path()] {
        fs::write(artifact, b"stale").unwrap();
        let mut bytes = fs::read(file).unwrap();
        if file == registry {
            bytes.push(b' ');
        } else {
            let i = bytes.len() - 2;
            bytes[i] ^= 1;
        }
        fs::write(file, bytes).unwrap();
        run("export", &path, &args);
        assert_eq!(fs::read(artifact).unwrap(), expected);
    }
}

#[test]
fn parallel_errors_follow_sorted_input_paths() {
    let d = tempdir().unwrap();
    for name in ["z", "a"] {
        fs::write(d.path().join(format!("{name}.ab")), b"invalid").unwrap();
        fs::write(d.path().join(format!("{name}.yaml")), [255, 255]).unwrap();
    }
    for (command, first) in [("stats", "a.ab"), ("parse-yaml", "a.yaml")] {
        for jobs in ["1", "4"] {
            let result = invoke(command, d.path(), &["--jobs", jobs]);
            assert!(!result.status.success());
            assert!(String::from_utf8_lossy(&result.stderr).contains(first));
        }
    }
}
#[cfg(feature = "decode")]
#[test]
fn vorbis_and_texture_commands() {
    let dir = tempdir().unwrap();
    let out = dir.path();
    run(
        "export",
        &samples().join("char_118_yuki.ab"),
        &[
            "--class-id",
            "83",
            "--decode",
            "--audio-format",
            "ogg",
            "-o",
            name(out),
        ],
    );
    let rows = report(out);
    assert_eq!(rows.len(), 35);
    for row in rows {
        assert_eq!(row["status"], "decoded");
        assert!(fs::read(output(&row)).unwrap().starts_with(b"OggS"));
    }
    let banner = samples().join("banner_1");
    let folder = out.join("texture");
    run(
        "export",
        &banner,
        &["--class-id", "28", "--decode", "-o", name(&folder)],
    );
    let row = &report(&folder)[0];
    let result = out.join("edited.ab");
    run(
        "edit-texture",
        &banner,
        &[
            "--path-id",
            &row["path_id"].to_string(),
            "--image",
            name(output(row)),
            "--format",
            "RGBA32",
            "--packer",
            "lz4",
            "--verify",
            "-o",
            name(&result),
        ],
    );
    let env = unity_asset::Environment::load(result).unwrap();
    let texture = env
        .objects()
        .unwrap()
        .into_iter()
        .find_map(|id| env.get_typed::<unity_asset::typed::Texture2DRef>(id).ok())
        .unwrap();
    assert!(
        texture
            .image_data()
            .unwrap()
            .as_raw_bytes()
            .is_some_and(|data| !data.is_empty())
    );
}
fn asset_fixture(dir: &Path, objects: &[(i32, Vec<u8>)], scripts: &[i64]) -> PathBuf {
    let mut meta = b"2020.3.0f1\0".to_vec();
    meta.extend(19i32.to_le_bytes());
    meta.push(0);
    let count = objects.len() as u32;
    meta.extend(count.to_le_bytes());
    let mut script = 0i16;
    for (id, _) in objects {
        meta.extend(id.to_le_bytes());
        meta.push(0);
        if *id == 114 {
            meta.extend(script.to_le_bytes());
            script += 1;
            meta.extend([script as u8; 16]);
        } else {
            meta.extend((-1i16).to_le_bytes());
        }
        meta.extend([0; 16]);
    }
    meta.extend(count.to_le_bytes());
    meta.resize(meta.len().next_multiple_of(4), 0);
    let mut data = Vec::new();
    for (index, (_, bytes)) in objects.iter().enumerate() {
        data.resize(data.len().next_multiple_of(8), 0);
        meta.extend((index as i64 - 42).to_le_bytes());
        meta.extend((data.len() as u32).to_le_bytes());
        meta.extend((bytes.len() as u32).to_le_bytes());
        meta.extend((index as i32).to_le_bytes());
        data.extend_from_slice(bytes);
    }
    meta.extend((scripts.len() as u32).to_le_bytes());
    for path in scripts {
        meta.extend([0; 4]);
        meta.extend(path.to_le_bytes());
    }
    meta.extend([0; 9]);
    let offset = (20 + meta.len()).next_multiple_of(16);
    let mut file = Vec::new();
    for size in [meta.len(), offset + data.len(), 17, offset] {
        file.extend((size as u32).to_be_bytes());
    }
    file.extend([0; 4]);
    file.extend(meta);
    file.resize(offset, 0);
    file.extend(data);
    let path = dir.join("text.assets");
    fs::write(&path, file).unwrap();
    path
}

fn sized(bytes: &[u8]) -> Vec<u8> {
    let mut data = (bytes.len() as u32).to_le_bytes().to_vec();
    data.extend(bytes);
    data.resize(data.len().next_multiple_of(4), 0);
    data
}

#[cfg(feature = "decode")]
#[test]
fn shader_font_and_mono_export() {
    for (id, class, field, data, extension) in [
        (48, "Shader", "m_Script", &b"old"[..], "shader"),
        (128, "Font", "m_FontData", b"\0\x01\0\0font", "ttf"),
        (128, "Font", "m_FontData", b"old", "bin"),
        (114, "MonoBehaviour", "m_Name", b"old", "json"),
    ] {
        let dir = tempdir().unwrap();
        let path = asset_fixture(dir.path(), &[(id, sized(data))], &[]);
        let registry = dir.path().join("registry.json");
        let field_type = if id == 128 { "TypelessData" } else { "string" };
        let schema = serde_json::json!({"schema":2,"entries":[{"class_id":id,"type_tree":{"nodes":[
            {"type_name":class,"name":"Base"},
            {"type_name":field_type,"name":field,"level":1,"meta_flags":16384}
        ]}}]});
        fs::write(&registry, schema.to_string()).unwrap();
        let out = dir.path().join("out");
        run(
            "export",
            &path,
            &[
                "--decode",
                "--no-builtin-tpk",
                "--typetree-registry",
                name(&registry),
                "-o",
                name(&out),
            ],
        );
        let row = &report(&out)[0];
        if id == 114 {
            assert_eq!(row["status"], "partial");
            assert!(
                row["reason"]
                    .as_str()
                    .unwrap()
                    .contains("partial script schema")
            );
        } else {
            assert_eq!(row["status"], "decoded");
        }
        assert_eq!(output(row).extension().unwrap(), extension);
        assert!(
            fs::read(output(row))
                .unwrap()
                .windows(data.len())
                .any(|window| window == data)
        );
    }
}
