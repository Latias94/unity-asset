use std::{fs, io::ErrorKind, net::SocketAddr, path::PathBuf};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use reqwest::{Method, RequestBuilder, Response, Url};

const DEFAULT_URL: &str = "http://127.0.0.1:9781";
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Parser)]
#[command(name = "unity-asset-search")]
struct Args {
    /// Override the discovered daemon URL.
    #[arg(long, visible_alias = "base-url", global = true)]
    url: Option<Url>,

    /// Override the discovered bearer token.
    #[arg(long, global = true)]
    token: Option<String>,

    /// Unity project to use for endpoint discovery.
    #[arg(long, default_value = ".", global = true)]
    project_root: PathBuf,

    /// Discover the endpoint in a custom daemon index directory.
    #[arg(long, global = true)]
    index_dir: Option<PathBuf>,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    Search {
        query: String,

        /// Filter by kind (shorthand for adding `type:<KIND>` to the query).
        ///
        /// Examples: `Prefab`, `Scene`, `Script`, `BundleContainer`.
        #[arg(long)]
        r#type: Option<String>,

        /// Filter by path prefix (shorthand for adding `in:"<PREFIX>"` to the query).
        ///
        /// Examples: `Assets/UI`, `Packages/com.company.product/`.
        #[arg(long)]
        in_path: Option<String>,

        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    Health,
    References {
        guid: String,

        #[arg(long, allow_negative_numbers = true)]
        file_id: Option<i64>,

        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    Suggest {
        prefix: String,

        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    Bench {
        #[arg(long)]
        query: Vec<String>,

        #[arg(long, default_value = "scripts/bench_queries.txt")]
        query_file: String,

        #[arg(long, default_value_t = 1)]
        warmup: usize,

        #[arg(long, default_value_t = 1)]
        repeat: usize,

        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    Status,
    Reindex {
        #[arg(long)]
        full: bool,

        #[arg(long, value_name = "PATH")]
        path: Vec<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    run(Args::parse()).await
}

async fn run(args: Args) -> Result<()> {
    let client = ApiClient::discover(&args)?;
    match args.cmd {
        Cmd::Search {
            query,
            r#type,
            in_path,
            limit,
        } => {
            let query = build_search_query(&query, r#type.as_deref(), in_path.as_deref());
            print_json(client.search(&query, limit), "GET /v1/search").await
        }
        Cmd::Health => {
            print_json(client.request(Method::GET, "/v1/health"), "GET /v1/health").await
        }
        Cmd::References {
            guid,
            file_id,
            limit,
        } => references(&client, &guid, file_id, limit).await,
        Cmd::Suggest { prefix, limit } => {
            print_json(
                client
                    .request(Method::GET, "/v1/suggest")
                    .query(&[("prefix", prefix), ("limit", limit.to_string())]),
                "GET /v1/suggest",
            )
            .await
        }
        Cmd::Bench {
            query,
            query_file,
            warmup,
            repeat,
            limit,
        } => bench(&client, &query, &query_file, warmup, repeat, limit).await,
        Cmd::Status => {
            print_json(client.request(Method::GET, "/v1/status"), "GET /v1/status").await
        }
        Cmd::Reindex { full, path } => reindex(&client, full, &path).await,
    }
}

#[derive(serde::Deserialize)]
struct EndpointDescriptor {
    version: u32,
    listen_addr: String,
    token: String,
}

struct ApiClient {
    http: reqwest::Client,
    base_url: String,
    token: Option<String>,
}

impl ApiClient {
    fn discover(args: &Args) -> Result<Self> {
        let index_dirs = if let Some(dir) = &args.index_dir {
            vec![dir.clone()]
        } else {
            vec![
                args.project_root.join("Library/unity-asset-search"),
                args.project_root.join(".unity-asset-search"),
            ]
        };
        let endpoint = if args.url.is_none() || args.token.is_none() {
            read_discovery_file(&index_dirs, "endpoint.v1.json")?
                .map(|bytes| -> Result<EndpointDescriptor> {
                    let endpoint: EndpointDescriptor =
                        serde_json::from_slice(&bytes).context("parse endpoint.v1.json")?;
                    anyhow::ensure!(
                        endpoint.version == 1,
                        "unsupported endpoint descriptor version: {}",
                        endpoint.version
                    );
                    Ok(endpoint)
                })
                .transpose()?
        } else {
            None
        };
        let url = match (&args.url, &endpoint) {
            (Some(url), _) => url.clone(),
            (None, Some(endpoint)) => {
                let addr: SocketAddr = endpoint
                    .listen_addr
                    .parse()
                    .context("invalid endpoint listen address")?;
                Url::parse(&format!("http://{addr}"))?
            }
            (None, None) => Url::parse(DEFAULT_URL)?,
        };
        anyhow::ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.query().is_none()
                && url.fragment().is_none(),
            "daemon URL must be HTTP(S) without a query or fragment"
        );
        let token = match (args.token.clone(), endpoint) {
            (Some(token), _) | (None, Some(EndpointDescriptor { token, .. })) => Some(token),
            (None, None) => read_discovery_file(&index_dirs, "token")?
                .map(|bytes| -> Result<String> {
                    Ok(std::str::from_utf8(&bytes)
                        .context("decode legacy token")?
                        .trim()
                        .to_owned())
                })
                .transpose()?,
        };
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            http,
            base_url: url.as_str().trim_end_matches('/').to_owned(),
            token,
        })
    }

    fn request(&self, method: Method, route: &str) -> RequestBuilder {
        let request = self
            .http
            .request(method, format!("{}{route}", self.base_url));
        match &self.token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    fn search(&self, query: &str, limit: usize) -> RequestBuilder {
        self.request(Method::GET, "/v1/search")
            .query(&[("q", query), ("limit", &limit.to_string())])
    }
}

fn read_discovery_file(index_dirs: &[PathBuf], name: &str) -> Result<Option<Vec<u8>>> {
    for dir in index_dirs {
        let path = dir.join(name);
        match fs::read(&path) {
            Ok(bytes) => return Ok(Some(bytes)),
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
        }
    }
    Ok(None)
}

fn build_search_query(raw: &str, kind: Option<&str>, in_path: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(kind) = kind.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("type:{kind}"));
    }
    if let Some(prefix) = in_path.map(str::trim).filter(|s| !s.is_empty()) {
        let quoted = if prefix.contains(' ') || prefix.contains('"') {
            prefix.replace('"', "\\\"")
        } else {
            prefix.to_string()
        };
        parts.push(format!("in:\"{quoted}\""));
    }
    let raw = raw.trim();
    if !raw.is_empty() {
        parts.push(raw.to_string());
    }
    parts.join(" ").trim().to_string()
}

async fn references(
    client: &ApiClient,
    guid: &str,
    file_id: Option<i64>,
    limit: usize,
) -> Result<()> {
    let mut params: Vec<(String, String)> = vec![
        ("guid".to_string(), guid.to_string()),
        ("limit".to_string(), limit.to_string()),
    ];
    if let Some(file_id) = file_id {
        params.push(("file_id".to_string(), file_id.to_string()));
    }
    print_json(
        client.request(Method::GET, "/v1/references").query(&params),
        "GET /v1/references",
    )
    .await
}

async fn bench(
    client: &ApiClient,
    inline_queries: &[String],
    query_file: &str,
    warmup: usize,
    repeat: usize,
    limit: usize,
) -> Result<()> {
    let mut queries = Vec::new();
    queries.extend(inline_queries.iter().cloned());
    queries.extend(load_queries_from_file(query_file).unwrap_or_default());
    queries.retain(|q| !q.trim().is_empty());

    if queries.is_empty() {
        anyhow::bail!("no queries provided (use --query or --query-file)");
    }

    for q in &queries {
        for _ in 0..warmup {
            let _ = search_once(client, q, limit).await?;
        }
    }

    let mut tooks = Vec::new();
    for q in &queries {
        for _ in 0..repeat {
            let took_ms = search_once(client, q, limit).await?;
            tooks.push(took_ms);
        }
    }
    tooks.sort();

    let p50 = percentile(&tooks, 0.50);
    let p95 = percentile(&tooks, 0.95);
    let max = tooks.last().copied().unwrap_or(0);

    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "queries": queries.len(),
            "runs": tooks.len(),
            "p50_ms": p50,
            "p95_ms": p95,
            "max_ms": max,
        }))?
    );

    Ok(())
}

async fn search_once(client: &ApiClient, query: &str, limit: usize) -> Result<u128> {
    let json = fetch_json(
        client.search(query, limit),
        &format!("GET /v1/search (q={query})"),
    )
    .await?;
    let took_ms = json
        .get("took_ms")
        .and_then(|v| v.as_u64())
        .map(|v| v as u128)
        .unwrap_or(0);
    Ok(took_ms)
}

fn load_queries_from_file(path: &str) -> Result<Vec<String>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read queries: {path}"))?;
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect())
}

fn percentile(sorted: &[u128], p: f64) -> u128 {
    if sorted.is_empty() {
        return 0;
    }
    let p = p.clamp(0.0, 1.0);
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx]
}

async fn reindex(client: &ApiClient, full: bool, paths: &[String]) -> Result<()> {
    let mut params = Vec::new();
    if full {
        params.push(("full", "true"));
    }
    params.extend(paths.iter().map(|path| ("path", path.as_str())));
    print_json(
        client.request(Method::POST, "/v1/reindex").query(&params),
        "POST /v1/reindex",
    )
    .await
}

async fn print_json(req: RequestBuilder, ctx: &str) -> Result<()> {
    let json = fetch_json(req, ctx).await?;
    println!("{}", serde_json::to_string_pretty(&json)?);
    Ok(())
}

async fn fetch_json(req: RequestBuilder, ctx: &str) -> Result<serde_json::Value> {
    let resp = req.send().await.with_context(|| format!("request {ctx}"))?;
    let status = resp.status();
    let body = read_response_body(resp, MAX_RESPONSE_BYTES)
        .await
        .with_context(|| format!("read body {ctx} ({status})"))?;

    let parsed: Result<serde_json::Value, _> = serde_json::from_slice(&body);
    if !status.is_success() {
        if let Ok(json) = &parsed
            && let Some(msg) = json.get("error").and_then(|v| v.as_str())
        {
            anyhow::bail!("{ctx} failed: {status}: {msg}");
        }
        anyhow::bail!("{ctx} failed: {status}: {}", String::from_utf8_lossy(&body));
    }

    parsed.with_context(|| format!("parse json {ctx}"))
}

async fn read_response_body(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    anyhow::ensure!(
        response
            .content_length()
            .is_none_or(|length| length <= limit as u64),
        "response exceeds maximum size of {limit} bytes"
    );
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(
            chunk.len() <= limit - body.len(),
            "response exceeds maximum size of {limit} bytes"
        );
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests;
