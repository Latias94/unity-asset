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
    let app = router(AppState::new(index.clone(), "test".into(), paths));
    let uri = "/v1/reindex?full=false&path=Assets/A.prefab&path=Assets/B.prefab";
    let unauthorized = app
        .clone()
        .oneshot(
            Request::post(uri)
                .header("Host", "127.0.0.1:9781")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    let response = app
        .clone()
        .oneshot(
            Request::post(uri)
                .header("Host", "127.0.0.1:9781")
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
                    .header("Host", "127.0.0.1:9781")
                    .header("Authorization", "Bearer test")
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
        .clone()
        .oneshot(
            Request::get(format!(
                "/v1/references?guid={guid}&file_id={}&limit=1",
                i64::MIN
            ))
            .header("Host", "127.0.0.1:9781")
            .header("Authorization", "Bearer test")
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
    assert_eq!(body["truncated"], true);
    let cursor = body["next_cursor"].as_str().unwrap();
    let response = app
        .oneshot(
            Request::get(format!(
                "/v1/references?guid={guid}&limit=1&cursor={cursor}"
            ))
            .header("Host", "127.0.0.1:9781")
            .header("Authorization", "Bearer test")
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let next: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(next["total_hits"], 2);
    assert_eq!(next["truncated"], false);
    assert!(next.get("next_cursor").is_none_or(|value| value.is_null()));
    assert_ne!(body["hits"][0]["stable_id"], next["hits"][0]["stable_id"]);
    assert_eq!(body["generation"], next["generation"]);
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
    let roots = IndexPaths::for_project(
        temp.path().to_owned(),
        Some(temp.path().join("Cache")),
        None,
    )
    .unwrap();
    let old = roots.project_root.join("Old");
    let new = roots.project_root.join("New");
    let cache = &roots.index_root_dir;
    std::fs::create_dir(&new).unwrap();
    let event = notify::Event::new(notify::EventKind::Modify(ModifyKind::Name(
        RenameMode::Both,
    )))
    .add_path(old.clone())
    .add_path(new.clone())
    .add_path(cache.join("state.json"));
    assert_eq!(watch_message(Ok(event), &roots).unwrap().paths, [old, new]);
}

fn project() -> (tempfile::TempDir, IndexPaths) {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir(temp.path().join("Assets")).unwrap();
    let paths = IndexPaths::for_project(temp.path().to_owned(), None, None).unwrap();
    (temp, paths)
}

#[test]
fn watch_rescan_and_error_force_reconcile_without_paths() {
    let (_temp, paths) = project();
    let event = notify::Event::new(notify::EventKind::Other).set_flag(notify::event::Flag::Rescan);
    for result in [Ok(event), Err(notify::Error::generic("lost events"))] {
        let msg = watch_message(result, &paths).unwrap();
        assert!(msg.force_full);
        assert!(msg.paths.is_empty());
    }
}

#[test]
fn watch_root_ignore_files_but_skip_unrelated_root_events() {
    let (_temp, paths) = project();
    let message = |name: &str| {
        watch_message(
            Ok(notify::Event::default().add_path(paths.project_root.join(name))),
            &paths,
        )
    };
    for name in [
        ".gitignore",
        ".ignore",
        ".unity-asset-search-ignore",
        "Assets/.ignore",
    ] {
        assert!(message(name).unwrap().force_full);
    }
    assert!(message("unrelated.txt").is_none());
    assert!(!message("Assets/Item.prefab").unwrap().force_full);
}

async fn wait_for_idle(state: &AppState) {
    tokio::time::timeout(Duration::from_secs(15), async {
        while state.queue.lock().unwrap().running {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("reindex queue did not drain");
}

#[tokio::test]
async fn startup_reconciles_offline_changes_unless_disabled() {
    use std::fs;
    let (_temp, paths) = project();
    let assets = paths.project_root.join("Assets");
    let guid = "12345678123456781234567812345678";
    fs::write(assets.join("View.prefab"), format!("--- !u!114 &-7\nMonoBehaviour:\n  m_Script: {{fileID: 11500000, guid: {guid}, type: 3}}\n")).unwrap();
    fs::write(assets.join("Widget.cs.meta"), format!("guid: {guid}\n")).unwrap();
    fs::write(assets.join("Widget.cs"), "class Before {}").unwrap();
    for name in ["Gone.prefab", "Old.prefab", "Edited.prefab"] {
        fs::write(assets.join(name), "").unwrap();
    }
    let index = SearchIndex::open_or_create(&paths).unwrap();
    index.reindex(&paths).unwrap();
    assert_eq!(index.status().unwrap().indexed_docs, 5);
    drop(index);
    fs::remove_file(assets.join("Gone.prefab")).unwrap();
    fs::rename(assets.join("Old.prefab"), assets.join("Moved.prefab")).unwrap();
    fs::write(
        assets.join("Edited.prefab"),
        "--- !u!1 &2\nGameObject:\n  m_Name: Revised\n",
    )
    .unwrap();
    fs::write(assets.join("Widget.cs"), "class NewSymbol {}").unwrap();
    let state = AppState::new(
        SearchIndex::open_or_create(&paths).unwrap(),
        String::new(),
        paths,
    );
    state.startup(true);
    assert!(!state.queue.lock().unwrap().running);
    assert_eq!(
        state
            .index
            .search("t:Prefab Before", 10)
            .unwrap()
            .total_hits,
        1
    );
    state.startup(false);
    wait_for_idle(&state).await;
    let status = state.index.status().unwrap();
    assert_eq!(
        status.last_reindex_kind.as_deref(),
        Some("full_scan_incremental")
    );
    assert_eq!(status.indexed_docs, 4);
    for name in ["Gone", "Old", "Before"] {
        assert_eq!(
            state
                .index
                .search(&format!("t:Prefab {name}"), 10)
                .unwrap()
                .total_hits,
            0
        );
    }
    for (name, path) in [
        ("Moved", "Moved"),
        ("Revised", "Edited"),
        ("NewSymbol", "View"),
    ] {
        let hits = state
            .index
            .search(&format!("t:Prefab {name}"), 10)
            .unwrap()
            .hits;
        assert_eq!(hits[0].path, format!("Assets/{path}.prefab"));
    }
}

#[tokio::test]
async fn failed_scheduled_reconcile_retries_without_another_event() {
    use std::fs;
    let (_temp, paths) = project();
    fs::write(paths.project_root.join("Assets/New.prefab"), "").unwrap();
    let state = AppState::new(
        SearchIndex::open_or_create(&paths).unwrap(),
        String::new(),
        paths,
    );
    let blocked = state.paths.state_path.with_extension("tmp");
    fs::create_dir(&blocked).unwrap();
    state.startup(false);
    tokio::time::timeout(Duration::from_secs(10), async {
        while state.queue.lock().unwrap().pending.is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("failed pass did not queue a retry");
    assert_eq!(state.index.status().unwrap().indexed_docs, 0);
    fs::remove_dir(blocked).unwrap();
    wait_for_idle(&state).await;
    assert_eq!(state.index.status().unwrap().indexed_docs, 1);
}

#[tokio::test(flavor = "current_thread")]
async fn busy_async_requests_merge_paths_and_upgrade_the_follow_up_to_full() {
    let (_temp, paths) = project();
    for name in ["A", "B", "C", "Other"] {
        std::fs::write(paths.project_root.join(format!("Assets/{name}.prefab")), "").unwrap();
    }
    let state = AppState::new(
        SearchIndex::open_or_create(&paths).unwrap(),
        "test".into(),
        paths,
    );
    let app = router(state.clone());
    let request = |query: &str| {
        let response = app.clone().oneshot(
            Request::post(format!("/v1/reindex?wait=false&{query}"))
                .header("Host", "127.0.0.1:9781")
                .header("Authorization", "Bearer test")
                .body(Body::empty())
                .unwrap(),
        );
        async move {
            let response = response.await.unwrap();
            assert_eq!(response.status(), StatusCode::ACCEPTED);
            let body: serde_json::Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap())
                    .unwrap();
            assert_eq!(body["ok"], true);
            assert_eq!(body["indexing"], true);
            body["started"].as_bool().unwrap()
        }
    };
    // On a single-thread runtime the worker cannot finish until this task
    // yields. Exercise the busy window before index progress is even visible.
    assert!(request("path=Assets/A.prefab").await);
    assert!(!request("path=Assets/B.prefab").await);
    assert!(!request("paths=Assets/C.prefab&path=Assets/B.prefab").await);
    wait_for_idle(&state).await;
    let status = state.index.status().unwrap();
    assert_eq!(status.indexed_docs, 3);
    assert_eq!(status.last_changed_paths, Some(2));
    assert!(request("path=Assets/A.prefab").await);
    assert!(!request("path=Assets/B.prefab").await);
    assert!(!request("full=true").await);
    assert!(!request("path=Assets/C.prefab").await);
    wait_for_idle(&state).await;
    let status = state.index.status().unwrap();
    assert_eq!(status.indexed_docs, 4);
    assert_eq!(status.last_reindex_kind.as_deref(), Some("full_scan_full"));
}

#[tokio::test]
async fn auth_middleware_protects_every_route_and_rejects_browser_requests() {
    let (_temp, paths) = project();
    let app = router(AppState::new(
        SearchIndex::open_or_create(&paths).unwrap(),
        "capability".into(),
        paths,
    ));
    for (method, uri) in [
        ("GET", "/v1/health"),
        ("GET", "/v1/status"),
        ("GET", "/v1/search?q=Button"),
        ("GET", "/v1/suggest?prefix=But"),
        (
            "GET",
            "/v1/references?guid=0123456789abcdef0123456789abcdef",
        ),
        ("POST", "/v1/reindex"),
        ("POST", "/v1/shutdown"),
    ] {
        for (token, origin, host, expected) in [
            (None, None, "127.0.0.1:9781", StatusCode::UNAUTHORIZED),
            (
                Some("Bearer wrong"),
                None,
                "127.0.0.1:9781",
                StatusCode::UNAUTHORIZED,
            ),
            (
                Some("Bearer capability-extra"),
                None,
                "127.0.0.1:9781",
                StatusCode::UNAUTHORIZED,
            ),
            (
                Some("Bearer capability"),
                Some("null"),
                "127.0.0.1:9781",
                StatusCode::FORBIDDEN,
            ),
            (
                Some("Bearer capability"),
                Some("http://127.0.0.1:9781"),
                "127.0.0.1:9781",
                StatusCode::FORBIDDEN,
            ),
            (
                Some("Bearer capability"),
                None,
                "attacker.example:9781",
                StatusCode::FORBIDDEN,
            ),
            (
                Some("Bearer capability"),
                None,
                "127.0.0.1:1234",
                StatusCode::FORBIDDEN,
            ),
            (
                Some("Bearer capability"),
                None,
                "[::1]:9781",
                StatusCode::OK,
            ),
        ] {
            let mut request = Request::builder()
                .method(method)
                .uri(uri)
                .header("Host", host);
            if let Some(token) = token {
                request = request.header("Authorization", token);
            }
            if let Some(origin) = origin {
                request = request.header("Origin", origin);
            }
            let response = app
                .clone()
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                expected,
                "{method} {uri} {host} {origin:?}"
            );
            assert!(
                !response
                    .headers()
                    .contains_key("access-control-allow-origin")
            );
        }
    }
}

#[test]
fn host_validation_requires_one_numeric_loopback_host_and_matching_port() {
    assert!(!valid_loopback_host(&HeaderMap::new(), 9781));
    for host in ["127.0.0.1", "127.0.0.2:9781", "[::1]", "[::1]:9781"] {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, host.parse().unwrap());
        assert!(valid_loopback_host(&headers, 9781), "{host}");
        headers.append(header::HOST, "127.0.0.1:9781".parse().unwrap());
        assert!(!valid_loopback_host(&headers, 9781));
    }
    for host in [
        "localhost:9781",
        "example.org",
        "192.0.2.1:9781",
        "0.0.0.0:9781",
        "[::]:9781",
        "[::1]:1234",
        "127.0.0.1:abc",
        "user@127.0.0.1:9781",
        "127.0.0.1:",
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, host.parse().unwrap());
        assert!(!valid_loopback_host(&headers, 9781), "{host}");
    }
}

#[tokio::test]
async fn references_rejects_non_hex_or_non_32_character_guids() {
    let (_temp, paths) = project();
    let app = router(AppState::new(
        SearchIndex::open_or_create(&paths).unwrap(),
        "test".into(),
        paths,
    ));
    for guid in [
        "",
        "abc",
        "0123456789abcdef0123456789abcde",
        "0123456789abcdef0123456789abcdef0",
        "g123456789abcdef0123456789abcdef",
        "01234567-89ab-cdef-0123-456789abcdef",
        "%200123456789abcdef0123456789abcdef",
        "0123456789abcdef0123456789abcdef%20",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::get(format!("/v1/references?guid={guid}"))
                    .header("Host", "127.0.0.1:9781")
                    .header("Authorization", "Bearer test")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{guid}");
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
        assert!(body["error"].as_str().unwrap().contains("32 hexadecimal"));
    }
}

fn descriptor(instance_id: &str) -> EndpointDescriptor {
    EndpointDescriptor {
        version: 1,
        project_root: PathBuf::from("."),
        instance_id: instance_id.to_owned(),
        listen_addr: "127.0.0.1:9781".into(),
        token: format!("capability-{instance_id}"),
    }
}

#[test]
fn endpoint_publication_is_atomic_and_old_cleanup_preserves_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("endpoint.v1.json");
    let mut guard = persist_endpoint(temp.path(), &descriptor("first")).unwrap();
    let reader_path = path.clone();
    let reader = std::thread::spawn(move || {
        for _ in 0..1000 {
            let bytes = fs::read(&reader_path).unwrap();
            let value: EndpointDescriptor = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value.token, format!("capability-{}", value.instance_id));
        }
    });
    for number in 0..32 {
        let value = descriptor(&format!("replacement-{number}"));
        let next = persist_endpoint(temp.path(), &value).unwrap();
        drop(guard);
        let published: EndpointDescriptor =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(published.instance_id, value.instance_id);
        guard = next;
    }
    reader.join().unwrap();
    drop(guard);
    assert!(!path.exists());
    let remaining: Vec<_> = fs::read_dir(temp.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(remaining, ["endpoint.v1.lock"]);
}

#[test]
fn failed_endpoint_publication_cleans_up_staged_file_without_removing_target() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("endpoint.v1.json");
    fs::create_dir(&path).unwrap();
    assert!(persist_endpoint(temp.path(), &descriptor("failed")).is_err());
    assert!(path.is_dir());
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
}

#[test]
fn poisoned_queue_and_watcher_status_remain_usable_during_cleanup() {
    let (_temp, paths) = project();
    let state = AppState::new(
        SearchIndex::open_or_create(&paths).unwrap(),
        "test".into(),
        paths,
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut queue = state.queue.lock().unwrap();
        queue.running = true;
        let _watcher = state.last_watcher_error.lock().unwrap();
        panic!("injected queue panic");
    }));
    assert!(result.is_err());
    drop(WorkerRunGuard {
        state: state.clone(),
    });
    assert!(!state.queue_guard().running);
    state.set_watcher_state(false, Some("recoverable".into()));
    assert_eq!(
        state
            .last_watcher_error
            .lock()
            .unwrap_err()
            .into_inner()
            .as_deref(),
        Some("recoverable")
    );
}

#[tokio::test]
async fn path_resolution_rejects_escapes_and_shutdown_signals_the_server() {
    let (_temp, paths) = project();
    let guid = "12345678123456781234567812345678";
    let assets = paths.project_root.join("Assets");
    fs::write(assets.join("Icon A.png.meta"), format!("guid: {guid}\n")).unwrap();
    fs::write(assets.join("Broken.meta"), "guid: bad").unwrap();
    fs::write(
        assets.join("View.prefab"),
        format!("--- !u!114 &-1\nMonoBehaviour:\n  icon: {{fileID: -17, guid: {guid}}}\n"),
    )
    .unwrap();
    let index = SearchIndex::open_or_create(&paths).unwrap();
    index.reindex(&paths).unwrap();
    let state = AppState::new(index, "test".into(), paths);
    let mut signal = state.shutdown.subscribe();
    let app = router(state.clone());
    for (query, expected) in [
        ("", 400),
        ("path=", 400),
        ("path=..%2Fescape", 400),
        ("path=%2Fabsolute", 400),
        ("path=Assets%2FBroken", 400),
        ("path=Assets%2FMissing", 400),
        ("path=Assets%2FIcon+A.png&file_id=-17", 200),
        ("guid=12345678123456781234567812345678&path=missing", 200),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::get(format!("/v1/references?{query}"))
                    .header("Host", "127.0.0.1:9781")
                    .header("Authorization", "Bearer test")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{query}");
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        if expected == 200 {
            assert_eq!(body["guid"], guid);
            assert_eq!(body["hits"][0]["source_path"], "Assets/View.prefab");
            assert!(
                body["hits"][0]["contexts"][0]
                    .get("target_file_id")
                    .is_none()
            );
        } else {
            assert!(body["error"].is_string());
        }
    }
    let response = app
        .oneshot(
            Request::post("/v1/shutdown")
                .header("Host", "127.0.0.1:9781")
                .header("Authorization", "Bearer test")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
    assert_eq!(body, serde_json::json!({"ok":true,"shutting_down":true}));
    assert!(state.draining.load(Ordering::Relaxed));
    assert!(*signal.borrow_and_update());
}

#[tokio::test]
async fn references_include_self_and_guid_search_http() {
    let (_temp, paths) = project();
    let assets = paths.project_root.join("Assets");
    let prefab_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let tex_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    fs::write(assets.join("Icon.png"), b"").unwrap();
    fs::write(assets.join("Icon.png.meta"), format!("guid: {tex_guid}\n")).unwrap();
    fs::write(
        assets.join("Panel.prefab"),
        format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Panel\n--- !u!114 &2\nMonoBehaviour:\n  m_GameObject: {{fileID: 1}}\n  icon: {{fileID: 21300000, guid: {tex_guid}, type: 3}}\n"
        ),
    )
    .unwrap();
    fs::write(
        assets.join("Panel.prefab.meta"),
        format!("guid: {prefab_guid}\n"),
    )
    .unwrap();

    let index = SearchIndex::open_or_create(&paths).unwrap();
    index.reindex_full(&paths).unwrap();
    let app = router(AppState::new(index, "test".into(), paths));

    for (uri, expected_total) in [
        (
            format!("/v1/references?guid={prefab_guid}&direction=outgoing"),
            1,
        ),
        (
            format!("/v1/references?guid={prefab_guid}&direction=outgoing&include_self=true"),
            2,
        ),
        (format!("/v1/references?guid={prefab_guid}"), 0),
        (
            format!("/v1/references?guid={prefab_guid}&include_self=true"),
            1,
        ),
        (format!("/v1/search?q=guid%3A{tex_guid}"), 1),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::get(&uri)
                    .header("Host", "127.0.0.1:9781")
                    .header("Authorization", "Bearer test")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(body["total_hits"], expected_total, "{uri}: {body}");
    }
}
