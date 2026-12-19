use super::*;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use tower::ServiceExt;

#[test]
fn loopback_is_the_default_and_remote_access_is_opt_in() {
    let args = Args::try_parse_from(["daemon", "--project-root", "."]).unwrap();
    assert!(args.listen.ip().is_loopback());
    assert!(!args.allow_non_loopback);
    assert!(validate_listen("[::1]:9781".parse().unwrap(), false).is_ok());
    for address in ["0.0.0.0:9781", "[::]:9781", "192.0.2.1:9781"] {
        let addr = address.parse().unwrap();
        assert!(validate_listen(addr, false).is_err());
        assert!(validate_listen(addr, true).is_ok());
    }
}

#[tokio::test]
async fn reindex_repeated_paths_and_signed_references() {
    let temp = tempfile::tempdir().unwrap();
    let assets = temp.path().join("Assets");
    std::fs::create_dir(&assets).unwrap();
    let guid = "12345678123456781234567812345678";
    let yaml = format!(
        "--- !u!114 &-17 stripped\nMonoBehaviour:\n  target: {{fileID: -9223372036854775808, guid: {guid}, type: 3}}\n"
    );
    for name in ["A.prefab", "B.prefab", "Other.prefab"] {
        std::fs::write(assets.join(name), &yaml).unwrap();
    }
    let paths = IndexPaths::for_project(temp.path().to_owned(), None, None).unwrap();
    let index = SearchIndex::open_or_create(&paths).unwrap();
    let app = router(AppState {
        paths,
        index: index.clone(),
        token: "test".into(),
    });
    let uri = "/v1/reindex?full=false&path=Assets/A.prefab&path=Assets/B.prefab";
    let unauthorized = app
        .clone()
        .oneshot(Request::post(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    let response = app
        .clone()
        .oneshot(
            Request::post(uri)
                .header("Authorization", "Bearer test")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    for uri in [
        "/v1/health",
        "/v1/status",
        "/v1/suggest?prefix=in%3AAssets&limit=1",
        "/v1/search?q=t%3APrefab&limit=10",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::get(uri)
                    .header("Origin", "https://example.org")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            !response
                .headers()
                .contains_key("access-control-allow-origin")
        );
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        match uri.split('?').next().unwrap() {
            "/v1/health" => assert_eq!(body["api_version"], 1),
            "/v1/status" => assert_eq!(body["indexed_docs"], 2),
            "/v1/suggest" => assert_eq!(body["suggestions"][0], "in:Assets/"),
            "/v1/search" => {
                assert_eq!(body["total_hits"], 2);
                let mut paths: Vec<_> = body["hits"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|hit| {
                        let path = hit["location"]["path"].as_str().unwrap();
                        assert_eq!(hit["stable_id"], format!("path:{path}"));
                        path
                    })
                    .collect();
                paths.sort();
                assert_eq!(paths, ["Assets/A.prefab", "Assets/B.prefab"]);
            }
            _ => unreachable!(),
        }
    }
    let response = app
        .oneshot(
            Request::get(format!(
                "/v1/references?guid={guid}&file_id={}&limit=1",
                i64::MIN
            ))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(body["file_id"], i64::MIN);
    assert_eq!(body["total_hits"], 2);
    let hits = body["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["contexts"][0]["field_hint"], "target");
    assert_eq!(hits[0]["objects"][0]["location"]["file_id"], -17);
}

#[test]
fn decodes_repeated_and_legacy_paths() {
    let params = parse_reindex("wait=false&path=Assets%2FA+B&paths=Assets%2FC%26D").unwrap();
    assert!(!params.wait);
    assert_eq!(params.paths, ["Assets/A B", "Assets/C&D"]);
    assert!(parse_reindex("full=maybe").is_err());
}

#[test]
fn watch_rename_keeps_missing_source_and_existing_directory() {
    use notify::event::{ModifyKind, RenameMode};
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("Old");
    let new = temp.path().join("New");
    let cache = temp.path().join("Cache");
    std::fs::create_dir(&new).unwrap();
    let event = notify::Event::new(notify::EventKind::Modify(ModifyKind::Name(
        RenameMode::Both,
    )))
    .add_path(old.clone())
    .add_path(new.clone())
    .add_path(cache.join("state.json"));
    assert_eq!(watch_message(event, &cache).unwrap().paths, [old, new]);
}
