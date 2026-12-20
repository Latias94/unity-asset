use std::{fs, process::Command};

#[test]
fn registry_serializes_concurrent_updates_and_preserves_replacements() {
    use unity_asset_search_index::registry::{register_endpoint, remove_endpoint};
    // Isolate process-wide environment even under the standard test harness.
    if let Some(dir) = std::env::var_os("UNITY_SEARCH_REGISTRY_TEST_CHILD") {
        let dir = std::path::PathBuf::from(dir);
        std::thread::scope(|scope| {
            for i in 0..8 {
                let root = dir.join(i.to_string());
                scope.spawn(move || {
                    register_endpoint(&root, &root.join("index"), "127.0.0.1:1".into()).unwrap()
                });
            }
        });
        let root = dir.join("0");
        register_endpoint(&root, &root.join("new"), "127.0.0.1:2".into()).unwrap();
        remove_endpoint(&root, &root.join("index/endpoint.v1.json")).unwrap();
        let registry: unity_asset_search_core::EndpointRegistry =
            serde_json::from_slice(&fs::read(dir.join("endpoints.v1.json")).unwrap()).unwrap();
        assert_eq!(
            registry.for_project(&root).unwrap().endpoint_path,
            root.join("new/endpoint.v1.json")
        );
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .env("UNITY_SEARCH_REGISTRY_TEST_CHILD", temp.path())
        .env("UNITY_SEARCH_REGISTRY_DIR", temp.path())
        .status()
        .unwrap();
    assert!(status.success());
    let file: serde_json::Value =
        serde_json::from_slice(&fs::read(temp.path().join("endpoints.v1.json")).unwrap()).unwrap();
    assert_eq!(file["version"], 1);
    assert_eq!(file["entries"].as_array().unwrap().len(), 8);
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
}
