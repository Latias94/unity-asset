use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use reqwest::{Method, RequestBuilder, Response, Url};
use serde_json::Value;
use std::{fs, io::ErrorKind, net::SocketAddr, path::PathBuf, time::Duration};
use unity_asset_search_core::{
    EndpointRegistry,
    registry::{self, discover_project_root},
};
mod daemon;
mod output;
mod skill;
use daemon::DaemonCommand;
use skill::SkillArgs;

const DEFAULT_URL: &str = "http://127.0.0.1:9781";
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum OutputFormat {
    Compact,
    Json,
    Paths,
}

#[derive(Debug, Parser)]
#[command(name = "unity-asset-search", version)]
struct Args {
    #[arg(
        short = 'p',
        long,
        visible_alias = "project-root",
        value_name = "DIR",
        env = "UNITY_SEARCH_PROJECT",
        global = true
    )]
    project: Option<PathBuf>,
    #[arg(
        long,
        env = "UNITY_SEARCH_INDEX_DIR",
        value_name = "DIR",
        global = true
    )]
    index_dir: Option<PathBuf>,
    #[arg(
        long,
        visible_alias = "base-url",
        env = "UNITY_SEARCH_URL",
        global = true
    )]
    url: Option<Url>,
    #[arg(
        long,
        env = "UNITY_SEARCH_TOKEN",
        hide_env_values = true,
        global = true
    )]
    token: Option<String>,
    #[arg(short = 'f', long, value_enum, default_value_t = OutputFormat::Compact, global = true)]
    format: OutputFormat,
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    #[command(visible_aliases = ["s", "find"])]
    Search {
        query: Vec<String>,
        #[arg(short = 't', long = "type", value_name = "KIND")]
        r#type: Option<String>,
        #[arg(long = "in", value_name = "PREFIX", visible_alias = "in-path")]
        in_path: Option<String>,
        /// Match exact asset .meta GUID(s) (repeatable or comma-separated).
        #[arg(long = "guid", value_name = "GUID")]
        guid: Vec<String>,
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
    },
    #[command(visible_alias = "references")]
    Refs(RefsArgs),
    Suggest {
        prefix: String,
        #[arg(short = 'n', long, default_value_t = 10)]
        limit: usize,
    },
    Status,
    #[command(visible_alias = "index")]
    Reindex {
        #[arg(long)]
        full: bool,
        #[arg(long, num_args=1.., value_name = "PATH")]
        path: Vec<String>,
        #[arg(long)]
        no_wait: bool,
    },
    #[command(subcommand)]
    Daemon(DaemonCommand),
    /// Install or print the embedded AI agent SKILL.md for unity-asset-search.
    Skill(SkillArgs),
    Health,
    Bench {
        #[arg(long)]
        query: Vec<String>,
        #[arg(long, default_value = "scripts/bench_queries.txt")]
        query_file: String,
        #[arg(long, default_value_t = 1)]
        warmup: usize,
        #[arg(long, default_value_t = 1)]
        repeat: usize,
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
    },
}

#[derive(Debug, clap::Args)]
struct RefsArgs {
    /// GUID or project-relative asset path, optionally suffixed with #file_id.
    target: String,
    #[arg(long, allow_negative_numbers = true)]
    file_id: Option<i64>,
    #[arg(short='d', long="dir", visible_alias="direction", default_value="incoming", value_parser=["incoming", "outgoing"])]
    direction: String,
    #[arg(short = 'n', long, default_value_t = 50)]
    limit: usize,
    #[arg(long)]
    cursor: Option<String>,
    /// Follow at most 20 pages.
    #[arg(long)]
    all: bool,
    /// Include intra-file {fileID} self-references.
    #[arg(long)]
    include_self: bool,
}

impl Args {
    fn project_root(&self) -> Result<PathBuf> {
        match &self.project {
            Some(dir) => Ok(dir.clone()),
            None => Ok(discover_project_root(&std::env::current_dir()?)),
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    run(Args::parse()).await
}

async fn run(args: Args) -> Result<()> {
    if let Cmd::Skill(skill_args) = &args.cmd {
        return match skill::run(&args, skill_args)? {
            skill::SkillOutcome::Printed(text) => {
                print!("{text}");
                Ok(())
            }
            skill::SkillOutcome::Installed(value) => {
                let result = output::render(&args, &value)?;
                if !result.is_empty() {
                    println!("{result}");
                }
                Ok(())
            }
        };
    }
    let client = ApiClient::discover(&args)?;
    let value = match &args.cmd {
        Cmd::Skill(_) => unreachable!(),
        Cmd::Daemon(command) => daemon::run(&args, &client, command).await?,
        Cmd::Search {
            query,
            r#type,
            in_path,
            guid,
            limit,
        } => {
            let query = build_search_query(
                &query.join(" "),
                r#type.as_deref(),
                in_path.as_deref(),
                guid,
            );
            anyhow::ensure!(
                !query.is_empty(),
                "supply a search query, --type, --in or --guid"
            );
            fetch_json(client.search(&query, *limit), "GET /v1/search").await?
        }
        Cmd::Refs(options) => references(&client, options).await?,
        Cmd::Suggest { prefix, limit } => {
            fetch_json(
                client
                    .request(Method::GET, "/v1/suggest")
                    .query(&[("prefix", prefix.as_str()), ("limit", &limit.to_string())]),
                "GET /v1/suggest",
            )
            .await?
        }
        Cmd::Health => {
            fetch_json(client.request(Method::GET, "/v1/health"), "GET /v1/health").await?
        }
        Cmd::Status => {
            fetch_json(client.request(Method::GET, "/v1/status"), "GET /v1/status").await?
        }
        Cmd::Reindex {
            full,
            path,
            no_wait,
        } => {
            let mut params = Vec::new();
            if *full {
                params.push(("full", "true"));
            }
            if *no_wait {
                params.push(("wait", "false"));
            }
            params.extend(path.iter().map(|p| ("path", p.as_str())));
            fetch_json(
                client.request(Method::POST, "/v1/reindex").query(&params),
                "POST /v1/reindex",
            )
            .await?
        }
        Cmd::Bench {
            query,
            query_file,
            warmup,
            repeat,
            limit,
        } => return bench(&client, query, query_file, *warmup, *repeat, *limit).await,
    };
    let result = output::render(&args, &value)?;
    if !result.is_empty() {
        println!("{result}");
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct EndpointDescriptor {
    version: u32,
    listen_addr: String,
    token: String,
}

struct ApiClient {
    endpoint_path: Option<PathBuf>,
    http: reqwest::Client,
    base_url: String,
    token: Option<String>,
}

impl ApiClient {
    fn discover(args: &Args) -> Result<Self> {
        let project = args.project_root()?;
        let defaults = [
            project.join("Library/unity-asset-search"),
            project.join(".unity-asset-search"),
        ];
        let mut endpoint_path = None;
        let mut legacy = None;
        if args.url.is_none() || args.token.is_none() {
            if let Some(dir) = &args.index_dir {
                let path = dir.join("endpoint.v1.json");
                if path.try_exists()? {
                    endpoint_path = Some(path);
                } else {
                    legacy = read_discovery_file(std::slice::from_ref(dir), "token")?;
                }
            } else {
                for dir in &defaults {
                    let path = dir.join("endpoint.v1.json");
                    if path.try_exists()? {
                        endpoint_path = Some(path);
                        break;
                    }
                }
                if endpoint_path.is_none()
                    && let Some(dir) = registry::registry_dir()
                    && let Some(bytes) = registry::read(&dir)?
                {
                    let registry: EndpointRegistry =
                        serde_json::from_slice(&bytes).context("parse endpoints.v1.json")?;
                    anyhow::ensure!(
                        registry.version == 1,
                        "unsupported endpoint registry version"
                    );
                    endpoint_path = registry
                        .for_project(&project)
                        .map(|entry| entry.endpoint_path.clone())
                        .filter(|path| path.is_file());
                }
                if endpoint_path.is_none() {
                    legacy = read_discovery_file(&defaults, "token")?;
                }
            }
        }
        Self::connect(endpoint_path, args.url.as_ref(), args.token.clone(), legacy)
    }

    fn connect(
        endpoint_path: Option<PathBuf>,
        url: Option<&Url>,
        token: Option<String>,
        legacy: Option<Vec<u8>>,
    ) -> Result<Self> {
        let endpoint = endpoint_path
            .as_ref()
            .map(|path| -> Result<EndpointDescriptor> {
                let endpoint: EndpointDescriptor =
                    serde_json::from_slice(&fs::read(path)?).context("parse endpoint.v1.json")?;
                anyhow::ensure!(
                    endpoint.version == 1,
                    "unsupported endpoint descriptor version: {}",
                    endpoint.version
                );
                Ok(endpoint)
            })
            .transpose()?;
        let url = match (url, &endpoint) {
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
        let token = match (token, endpoint) {
            (Some(token), _) | (None, Some(EndpointDescriptor { token, .. })) => Some(token),
            (None, None) => legacy
                .map(|bytes| -> Result<String> {
                    Ok(std::str::from_utf8(&bytes)
                        .context("decode legacy token")?
                        .trim()
                        .to_owned())
                })
                .transpose()?,
        };
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            endpoint_path,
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

fn build_search_query(
    raw: &str,
    kind: Option<&str>,
    in_path: Option<&str>,
    guids: &[String],
) -> String {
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
    for guid in guids.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        parts.push(format!("guid:{guid}"));
    }
    let raw = raw.trim();
    if !raw.is_empty() {
        parts.push(raw.to_string());
    }
    parts.join(" ").trim().to_string()
}

fn parse_target(target: &str, explicit: Option<i64>) -> (&str, &str, Option<i64>) {
    let (target, id) = match target.rsplit_once('#') {
        Some((path, id)) if let Ok(id) = id.parse::<i64>() => (path, explicit.or(Some(id))),
        _ => (target, explicit),
    };
    let key = if target.len() == 32 && target.bytes().all(|b| b.is_ascii_hexdigit()) {
        "guid"
    } else {
        "path"
    };
    (key, target, id)
}

async fn references(client: &ApiClient, options: &RefsArgs) -> Result<Value> {
    let (key, target, id) = parse_target(&options.target, options.file_id);
    let mut params = vec![
        (key, target.to_owned()),
        ("limit", options.limit.to_string()),
    ];
    if let Some(id) = id {
        params.push(("file_id", id.to_string()));
    }
    params.push(("direction", options.direction.clone()));
    if options.include_self {
        params.push(("include_self", "true".to_owned()));
    }
    let mut cursor = options.cursor.clone();
    let mut merged = Vec::new();
    let mut generation = None;
    for page in 1..=20 {
        let mut request = client.request(Method::GET, "/v1/references").query(&params);
        if let Some(cursor) = &cursor {
            request = request.query(&[("cursor", cursor)]);
        }
        let mut response = fetch_json(request, "GET /v1/references").await?;
        if !options.all {
            return Ok(response);
        }
        let current = response["generation"].as_u64();
        if page == 1 {
            generation = current;
        }
        anyhow::ensure!(
            current == generation,
            "index changed during pagination, retry the query"
        );
        merged.append(
            response["hits"]
                .as_array_mut()
                .context("missing reference hits")?,
        );
        cursor = response["next_cursor"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if cursor.is_none() || page == 20 {
            if response["total_hits"].is_null() {
                response["total_hits"] = merged.len().into();
            }
            response["hits"] = merged.into();
            return Ok(response);
        }
    }
    unreachable!()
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
    match load_queries_from_file(query_file) {
        Ok(extra) => queries.extend(extra),
        Err(err)
            if !inline_queries.is_empty()
                && err
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|err| err.kind() == ErrorKind::NotFound) => {}
        Err(err) => return Err(err),
    }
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
