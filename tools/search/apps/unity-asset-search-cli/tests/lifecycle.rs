//! The workspace test build provides the two sibling product binaries.
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn invoke(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_unity-asset-search"))
        .current_dir(root.join("Assets/UI"))
        .env_remove("UNITY_SEARCH_PROJECT")
        .env_remove("UNITY_SEARCH_TOKEN")
        .env_remove("UNITY_SEARCH_INDEX_DIR")
        .env_remove("UNITY_SEARCH_URL")
        .env("UNITY_SEARCH_REGISTRY_DIR", root.join("registry"))
        .args(args)
        .output()
        .unwrap()
}

fn json(root: &Path, args: &[&str]) -> Value {
    let mut command = vec!["--json"];
    command.extend(args);
    let out = invoke(root, &command);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

struct Cleanup<'a>(&'a Path);
impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        let _ = invoke(self.0, &["daemon", "stop"]);
    }
}

#[test]
fn ensure_reuses_daemon_and_stop_cleans_up_custom_endpoint() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("Assets/UI")).unwrap();
    fs::create_dir(root.join("ProjectSettings")).unwrap();
    let index = root.join("custom } 索引");
    let endpoint = index.join("endpoint.v1.json");
    let registry = root.join("registry/endpoints.v1.json");
    let source = "11111111111111111111111111111111";
    let icon = "22222222222222222222222222222222";
    let other = "33333333333333333333333333333333";
    fs::write(
        root.join("Assets/View.prefab.meta"),
        format!("guid: {source}\n"),
    )
    .unwrap();
    fs::write(
        root.join("Assets/UI/Icon.png.meta"),
        format!("guid: {icon}\n"),
    )
    .unwrap();
    fs::write(root.join("Assets/UI/Icon.png"), []).unwrap();
    fs::write(root.join("Assets/View.prefab"),format!("--- !u!114 &-3\nMonoBehaviour:\n  icon: {{fileID: -17, guid: {icon}}}\n  other: {{fileID: 7, guid: {other}}}\n")).unwrap();
    let _cleanup = Cleanup(root);
    let start = json(
        root,
        &[
            "daemon",
            "ensure",
            "--index-dir",
            index.to_str().unwrap(),
            "--no-auto-reindex",
            "--no-watch",
            "--everything",
        ],
    );
    assert_eq!(start["started"], true);
    assert_eq!(start["status"]["index_bundle_container_entries"], true);
    let descriptor: Value = serde_json::from_slice(&fs::read(&endpoint).unwrap()).unwrap();
    let text = fs::read_to_string(&registry).unwrap();
    assert!(!text.contains(descriptor["token"].as_str().unwrap()));
    let data: Value = serde_json::from_str(&text).unwrap();
    let entry = &data["entries"][0];
    assert_eq!(entry.as_object().unwrap().len(), 5);
    assert_eq!(entry["listen_addr"], descriptor["listen_addr"]);
    assert!(entry["updated_unix_ms"].as_u64().unwrap() > 0);
    assert_eq!(json(root, &["daemon", "status"])["running"], true);
    let reuse = json(root, &["daemon", "ensure"]);
    assert_eq!(reuse["started"], false);
    assert_eq!(reuse["url"], start["url"]);
    assert!(!invoke(root, &["daemon", "start"]).status.success());
    assert_eq!(json(root, &["reindex", "--full"])["ok"], true);
    let hits = json(
        root,
        &[
            "refs",
            "Assets/View.prefab",
            "--dir",
            "outgoing",
            "-n",
            "1",
            "--all",
        ],
    );
    assert_eq!(hits["hits"].as_array().unwrap().len(), 2);
    assert_eq!(hits["hits"][0]["location"]["guid"], icon);
    assert_eq!(hits["hits"][1]["source_kind"], "External");
    assert_eq!(hits["truncated"], false);
    let paths = invoke(root, &["refs", "Assets/UI/Icon.png#-17", "-f", "paths"]);
    assert_eq!(
        String::from_utf8(paths.stdout).unwrap().trim(),
        "Assets/View.prefab"
    );
    assert_eq!(json(root, &["daemon", "stop"])["running"], false);
    assert!(!endpoint.exists());
    let data: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    assert_eq!(data["entries"], serde_json::json!([]));
    assert_eq!(json(root, &["daemon", "status"])["running"], false);
    assert_eq!(
        json(root, &["daemon", "start", "--no-registry"])["started"],
        true
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(registry).unwrap()).unwrap(),
        data
    );
    assert_eq!(json(root, &["daemon", "stop"])["running"], false);
}
