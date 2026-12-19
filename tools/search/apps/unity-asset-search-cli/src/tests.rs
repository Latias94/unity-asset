use super::*;
use std::{
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn args(project: &Path, extra: &[&str]) -> Args {
    let mut values = vec![
        "search".to_owned(),
        "--project-root".to_owned(),
        project.display().to_string(),
    ];
    values.extend(extra.iter().map(|value| (*value).to_owned()));
    Args::try_parse_from(values).unwrap()
}

fn endpoint(index: &Path, address: &str, token: &str) {
    fs::create_dir_all(index).unwrap();
    fs::write(
        index.join("endpoint.v1.json"),
        serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "project_root": ".",
            "instance_id": "test-instance",
            "listen_addr": address,
            "token": token,
        }))
        .unwrap(),
    )
    .unwrap();
}

#[test]
fn discovers_both_default_index_locations_and_prefers_descriptor_to_legacy_token() {
    for location in ["Library/unity-asset-search", ".unity-asset-search"] {
        let temp = tempfile::tempdir().unwrap();
        let index = temp.path().join(location);
        endpoint(&index, "127.0.0.1:12345", "capability");
        fs::write(index.join("token"), "stale-token").unwrap();
        let client = ApiClient::discover(&args(temp.path(), &["status"])).unwrap();
        assert_eq!(client.base_url, "http://127.0.0.1:12345");
        assert_eq!(client.token.as_deref(), Some("capability"));
    }
}

#[test]
fn supports_legacy_token_fallback_and_independent_global_overrides() {
    let temp = tempfile::tempdir().unwrap();
    let index = temp.path().join(".unity-asset-search");
    fs::create_dir(&index).unwrap();
    fs::write(index.join("token"), "legacy-capability\n").unwrap();
    let client = ApiClient::discover(&args(temp.path(), &["health"])).unwrap();
    assert_eq!(client.base_url, DEFAULT_URL);
    assert_eq!(client.token.as_deref(), Some("legacy-capability"));

    endpoint(&index, "[::1]:12345", "discovered");
    let client =
        ApiClient::discover(&args(temp.path(), &["status", "--token", "override"])).unwrap();
    assert_eq!(client.base_url, "http://[::1]:12345");
    assert_eq!(client.token.as_deref(), Some("override"));
    for flag in ["--url", "--base-url"] {
        let client = ApiClient::discover(&args(
            temp.path(),
            &[flag, "http://127.0.0.1:12346/", "health"],
        ))
        .unwrap();
        assert_eq!(client.base_url, "http://127.0.0.1:12346");
        assert_eq!(client.token.as_deref(), Some("discovered"));
    }

    fs::write(index.join("endpoint.v1.json"), "invalid").unwrap();
    let client = ApiClient::discover(&args(
        temp.path(),
        &["--url", DEFAULT_URL, "--token", "explicit", "status"],
    ))
    .unwrap();
    assert_eq!(client.token.as_deref(), Some("explicit"));
    assert!(ApiClient::discover(&args(temp.path(), &["status"])).is_err());
}

#[test]
fn discovers_custom_index_and_rejects_unsupported_endpoint_versions() {
    let temp = tempfile::tempdir().unwrap();
    let index = temp.path().join("CustomIndex");
    endpoint(&index, "127.0.0.1:12345", "custom");
    let parsed = args(
        temp.path(),
        &["--index-dir", index.to_str().unwrap(), "status"],
    );
    let client = ApiClient::discover(&parsed).unwrap();
    assert_eq!(client.token.as_deref(), Some("custom"));
    fs::write(
        index.join("endpoint.v1.json"),
        r#"{"version":2,"listen_addr":"127.0.0.1:1","token":"other"}"#,
    )
    .unwrap();
    assert!(
        ApiClient::discover(&parsed)
            .err()
            .unwrap()
            .to_string()
            .contains("version")
    );
}

async fn serve(
    response: Vec<u8>,
    requests: usize,
) -> (SocketAddr, tokio::task::JoinHandle<Vec<String>>) {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let mut received = Vec::new();
        for _ in 0..requests {
            let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut headers = Vec::new();
            let mut buffer = [0; 4096];
            while !headers.windows(4).any(|window| window == b"\r\n\r\n") {
                let count = stream.read(&mut buffer).await.unwrap();
                assert_ne!(count, 0);
                headers.extend_from_slice(&buffer[..count]);
                assert!(headers.len() < 65536);
            }
            received.push(String::from_utf8(headers).unwrap());
            let _ = stream.write_all(&response).await;
        }
        received
    });
    (address, task)
}

#[tokio::test]
async fn every_subcommand_discovers_endpoint_and_sends_capability() {
    let cases: &[(&[&str], &str, usize)] = &[
        (&["health"], "GET /v1/health", 1),
        (&["status"], "GET /v1/status", 1),
        (&["search", "Button"], "GET /v1/search?q=Button&limit=20", 1),
        (
            &["suggest", "But"],
            "GET /v1/suggest?prefix=But&limit=10",
            1,
        ),
        (
            &[
                "references",
                "0123456789abcdef0123456789abcdef",
                "--file-id",
                "-17",
            ],
            "GET /v1/references?guid=0123456789abcdef0123456789abcdef&limit=50&file_id=-17",
            1,
        ),
        (
            &[
                "reindex",
                "--path",
                "Assets/A.prefab",
                "--path",
                "Assets/B.prefab",
            ],
            "POST /v1/reindex?path=Assets%2FA.prefab&path=Assets%2FB.prefab",
            1,
        ),
        (
            &[
                "bench",
                "--query",
                "Button",
                "--query-file",
                "missing-query-file",
                "--warmup",
                "1",
                "--repeat",
                "2",
            ],
            "GET /v1/search?q=Button&limit=20",
            3,
        ),
    ];
    for (command, expected, count) in cases {
        let (address, server) = serve(
            b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\nConnection: close\r\n\r\n{\"took_ms\":1}"
                .to_vec(),
            *count,
        )
        .await;
        let temp = tempfile::tempdir().unwrap();
        endpoint(
            &temp.path().join(".unity-asset-search"),
            &address.to_string(),
            "capability",
        );
        run(args(temp.path(), command)).await.unwrap();
        let received = server.await.unwrap();
        assert_eq!(received.len(), *count);
        for request in received {
            assert!(request.starts_with(expected), "{request}");
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer capability\r\n"),
                "{request}"
            );
        }
    }
}

#[tokio::test]
async fn response_reads_bound_known_chunked_and_connection_delimited_bodies() {
    for headers in [
        "Content-Length: 9\r\n",
        "Transfer-Encoding: chunked\r\n",
        "",
    ] {
        let body = if headers.starts_with("Transfer") {
            "5\r\n12345\r\n4\r\n6789\r\n0\r\n\r\n"
        } else {
            "123456789"
        };
        let (address, server) = serve(
            format!("HTTP/1.1 200 OK\r\n{headers}Connection: close\r\n\r\n{body}").into_bytes(),
            1,
        )
        .await;
        let response = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap();
        let error = read_response_body(response, 8).await.unwrap_err();
        assert!(error.to_string().contains("maximum size of 8 bytes"));
        server.await.unwrap();
    }
    let (address, server) = serve(
        b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\n12345678".to_vec(),
        1,
    )
    .await;
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://{address}"))
        .send()
        .await
        .unwrap();
    assert_eq!(read_response_body(response, 8).await.unwrap(), b"12345678");
    server.await.unwrap();
}

#[tokio::test]
async fn fetch_json_preserves_http_errors_and_rejects_oversized_errors() {
    for (body, expected) in [
        (r#"{"error":"denied"}"#, "denied"),
        ("plain failure", "plain failure"),
    ] {
        let (address, server) = serve(format!("HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes(), 1).await;
        let request = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{address}"));
        let error = fetch_json(request, "test").await.unwrap_err().to_string();
        assert!(
            error.contains("401 Unauthorized") && error.contains(expected),
            "{error}"
        );
        server.await.unwrap();
    }
    let (address, server) = serve(
        format!(
            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            MAX_RESPONSE_BYTES + 1
        )
        .into_bytes(),
        1,
    )
    .await;
    let request = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://{address}"));
    assert!(
        format!("{:#}", fetch_json(request, "test").await.unwrap_err()).contains("maximum size")
    );
    server.await.unwrap();
}

#[test]
fn accepts_signed_reference_ids() {
    let parsed = Args::try_parse_from([
        "search",
        "references",
        "abc",
        "--file-id",
        "-9223372036854775808",
    ])
    .unwrap();
    assert!(matches!(
        parsed.cmd,
        Cmd::References {
            file_id: Some(i64::MIN),
            ..
        }
    ));
}

#[test]
fn percentile_handles_empty_and_endpoints() {
    assert_eq!(percentile(&[], 0.50), 0);
    let sorted = [10u128, 20, 30, 40];
    assert_eq!(percentile(&sorted, 0.0), 10);
    assert_eq!(percentile(&sorted, 1.0), 40);
}
