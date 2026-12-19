use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::{Query, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use clap::Parser;
use notify::Watcher as _;
use rand::TryRngCore;
use tower_http::trace::TraceLayer;

use unity_asset_search_index::{IndexPaths, SearchIndex, SearchIndexOptions};

#[derive(Debug, Parser)]
#[command(name = "unity-asset-search-daemon")]
struct Args {
    #[arg(long)]
    project_root: PathBuf,

    #[arg(long)]
    index_dir: Option<PathBuf>,

    #[arg(long, value_name = "PATH")]
    scan_root: Vec<PathBuf>,

    #[arg(long)]
    scan_all: bool,

    #[arg(long, default_value = "127.0.0.1:9781")]
    listen: SocketAddr,

    /// Allow remote clients to access project data over HTTP.
    #[arg(long)]
    allow_non_loopback: bool,

    #[arg(long)]
    token: Option<String>,

    #[arg(long)]
    no_auto_reindex: bool,

    #[arg(long)]
    watch: bool,

    #[arg(long, default_value_t = 1500)]
    watch_debounce_ms: u64,

    /// When a watcher burst reports too many distinct paths, fall back to a full incremental scan.
    ///
    /// This is primarily to handle VCS operations like `git checkout` that can touch thousands of files.
    #[arg(long, default_value_t = 5000)]
    watch_full_scan_threshold: usize,

    /// Periodically run a full incremental scan to self-heal any missed watcher events.
    ///
    /// Set to 0 to disable.
    #[arg(long, default_value_t = 0)]
    watch_reconcile_interval_ms: u64,

    /// Also index AssetBundle `m_Container` asset paths (UnityPy-like discovery).
    ///
    /// This makes built-time asset paths searchable even when the source files are not present on disk.
    #[arg(long)]
    index_bundle_container_entries: bool,

    /// Preset for an Everything-like experience.
    ///
    /// Equivalent to enabling `--index-bundle-container-entries` and disabling `.gitignore` rules
    /// (bundles are commonly gitignored).
    #[arg(long, alias = "everything")]
    search_everything: bool,

    #[arg(long, hide = true)]
    unityflow: bool,

    /// Cap indexed container entries per bundle (prevents pathological bundles from exploding the index).
    #[arg(long, default_value_t = 50_000)]
    max_bundle_container_entries_per_bundle: usize,

    /// Do not apply ignore files (`.gitignore`, `.ignore`, `.unity-asset-search-ignore`) when scanning.
    ///
    /// This is useful for indexing build artifacts (e.g. `Assets/StreamingAssets/AssetBundles/`) that are commonly gitignored.
    #[arg(long)]
    no_ignore_files: bool,

    /// Ignore `.gitignore` rules while still honoring other ignore mechanisms.
    #[arg(long)]
    no_gitignore: bool,
}

struct AppState {
    queue: Mutex<ReindexQueue>,
    index: SearchIndex,
    token: String,
    paths: IndexPaths,
}

#[derive(Debug)]
enum Work {
    Paths(BTreeSet<PathBuf>),
    ScanRoots,
    Reconcile,
    Full,
}

impl Work {
    fn merge(&mut self, other: Self) {
        use Work::*;
        match (&mut *self, other) {
            (Full, _) | (_, Full) => *self = Full,
            (Reconcile, _) | (_, Reconcile) => *self = Reconcile,
            (ScanRoots, _) | (_, ScanRoots) => *self = ScanRoots,
            (Paths(paths), Paths(more)) => paths.extend(more),
        }
    }

    fn run(self, state: &AppState) -> anyhow::Result<()> {
        let index = &state.index;
        let paths = &state.paths;
        match self {
            Self::Full => index.reindex_full(paths),
            Self::Reconcile => index.reindex(paths),
            Self::ScanRoots => {
                // Resolve cross-root script moves in one generation.
                index.reindex_changed_paths(paths, &paths.scan_roots)?;
                index.note_reindex_summary(
                    "sharded_full_scan_incremental",
                    Some(paths.scan_roots.len() as u64),
                )
            }
            Self::Paths(changed) => index.reindex_changed_paths(paths, &Vec::from_iter(changed)),
        }
    }
}

type Completion = tokio::sync::oneshot::Sender<Result<(), String>>;

struct Batch {
    work: Work,
    waiters: Vec<Completion>,
    scheduled: bool,
}

#[derive(Default)]
struct ReindexQueue {
    running: bool,
    pending: Option<Batch>,
}

impl AppState {
    fn new(index: SearchIndex, token: String, paths: IndexPaths) -> Arc<Self> {
        Arc::new(Self {
            index,
            token,
            paths,
            queue: Mutex::default(),
        })
    }

    fn startup(self: &Arc<Self>, no_auto_reindex: bool) {
        if !no_auto_reindex {
            self.submit(Work::Reconcile, None);
        }
    }

    // Reserve the worker before spawning it. Submission and the transition to
    // idle share a lock so a request racing completion always has a consumer.
    fn submit(self: &Arc<Self>, work: Work, waiter: Option<Completion>) -> bool {
        let mut queue = self.queue.lock().unwrap();
        if let Some(batch) = &mut queue.pending {
            batch.work.merge(work);
            batch.scheduled |= waiter.is_none();
            batch.waiters.extend(waiter);
            return false;
        }
        let batch = Batch {
            work,
            scheduled: waiter.is_none(),
            waiters: waiter.into_iter().collect(),
        };
        if queue.running {
            queue.pending = Some(batch);
            return false;
        }
        queue.running = true;
        tokio::spawn(self.clone().drain(batch));
        true
    }

    async fn drain(self: Arc<Self>, mut batch: Batch) {
        let mut retry_delay = Duration::from_secs(1);
        loop {
            let state = self.clone();
            let result = tokio::task::spawn_blocking(move || batch.work.run(&state))
                .await
                .unwrap_or_else(|err| Err(err.into()))
                .map_err(|err| format!("{err:#}"));
            for waiter in batch.waiters {
                let _ = waiter.send(result.clone());
            }
            if let Err(err) = result
                && batch.scheduled
            {
                eprintln!("scheduled reindex failed: {err}, retrying in {retry_delay:?}");
                // Preserve dirty state even when no more events arrive. The
                // index upgrades a failed writer lease to a rebuild on retry.
                self.submit(Work::Reconcile, None);
                tokio::time::sleep(retry_delay).await;
                retry_delay = (retry_delay * 2).min(Duration::from_secs(30));
            } else {
                retry_delay = Duration::from_secs(1);
            }
            let mut queue = self.queue.lock().unwrap();
            let Some(next) = queue.pending.take() else {
                queue.running = false;
                return;
            };
            batch = next;
        }
    }
}

fn validate_listen(addr: SocketAddr, allow_non_loopback: bool) -> anyhow::Result<()> {
    anyhow::ensure!(
        addr.ip().is_loopback() || allow_non_loopback,
        "listening outside loopback requires --allow-non-loopback"
    );
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    validate_listen(args.listen, args.allow_non_loopback)?;
    let preset_everything = args.search_everything || args.unityflow;
    let index_bundle_container_entries = preset_everything || args.index_bundle_container_entries;
    let no_gitignore = preset_everything || args.no_gitignore;

    let scan_roots = if args.scan_all {
        Some(vec![PathBuf::from(".")])
    } else if args.scan_root.is_empty() {
        None
    } else {
        Some(args.scan_root.clone())
    };
    let paths = IndexPaths::for_project(args.project_root, args.index_dir, scan_roots)?;
    let options = SearchIndexOptions {
        index_bundle_container_entries,
        max_bundle_container_entries_per_bundle: args.max_bundle_container_entries_per_bundle,
        respect_ignore_files: !args.no_ignore_files,
        respect_project_gitignore: !no_gitignore,
    };
    let index = SearchIndex::open_or_create_with_options(&paths, options)?;

    let token = args.token.unwrap_or_else(generate_token);
    persist_token(&paths.index_root_dir, &token)?;
    persist_pid(&paths.index_root_dir)?;

    eprintln!(
        "unity-asset-search-daemon listening on {} (index: {}, token file: {})",
        args.listen,
        paths.index_root_dir.display(),
        paths.index_root_dir.join("token").display()
    );
    eprintln!(
        "options: index_bundle_container_entries={} max_bundle_container_entries_per_bundle={} respect_ignore_files={} respect_project_gitignore={}",
        index_bundle_container_entries,
        args.max_bundle_container_entries_per_bundle,
        !args.no_ignore_files,
        !no_gitignore
    );

    let state = AppState::new(index, token, paths);
    state.startup(args.no_auto_reindex);

    if args.watch {
        let debounce = Duration::from_millis(args.watch_debounce_ms.max(100));
        let full_scan_threshold = args.watch_full_scan_threshold;
        let watch_state = state.clone();
        tokio::spawn(async move {
            if let Err(err) = watch_and_reindex(watch_state, debounce, full_scan_threshold).await {
                eprintln!("watch error: {err}");
            }
        });

        if args.watch_reconcile_interval_ms > 0 {
            let state = state.clone();
            let interval = Duration::from_millis(args.watch_reconcile_interval_ms);
            tokio::spawn(async move {
                reconcile_loop(state, interval).await;
            });
        }
    }

    let app = router(state);
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

fn router(state: Arc<AppState>) -> axum::Router {
    axum::Router::new()
        .route("/v1/health", get(health))
        .route("/v1/search", get(search))
        .route("/v1/status", get(status))
        .route("/v1/suggest", get(suggest))
        .route("/v1/references", get(references))
        .route("/v1/reindex", post(reindex))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

#[derive(Debug, serde::Serialize)]
struct HealthResponse {
    ok: bool,
    api_version: u32,
    version: &'static str,
}

async fn health() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(HealthResponse {
            ok: true,
            api_version: 1,
            version: env!("CARGO_PKG_VERSION"),
        }),
    )
        .into_response()
}

#[derive(Debug, serde::Deserialize)]
struct SearchQuery {
    q: String,
    limit: Option<usize>,
}

async fn search(
    State(state): State<Arc<AppState>>,
    Query(q): Query<SearchQuery>,
) -> impl IntoResponse {
    let limit = q.limit.unwrap_or(20).clamp(1, 200);
    let index = state.index.clone();
    let project_root = state.paths.project_root.clone();
    let query = q.q.clone();
    match tokio::task::spawn_blocking(move || index.search_enriched(&project_root, &query, limit))
        .await
    {
        Ok(Ok(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(Err(err)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn status(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let index = state.index.clone();
    match tokio::task::spawn_blocking(move || index.status()).await {
        Ok(Ok(mut resp)) => {
            // Include the window before the first progress update and between batches.
            resp.indexing |= state.queue.lock().unwrap().running;
            (StatusCode::OK, Json(resp)).into_response()
        }
        Ok(Err(err)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, serde::Deserialize)]
struct SuggestQuery {
    prefix: Option<String>,
    limit: Option<usize>,
}

async fn suggest(
    State(state): State<Arc<AppState>>,
    Query(q): Query<SuggestQuery>,
) -> impl IntoResponse {
    let prefix = q.prefix.unwrap_or_default();
    let limit = q.limit.unwrap_or(10).clamp(1, 50);
    let index = state.index.clone();
    match tokio::task::spawn_blocking(move || index.suggest(&prefix, limit)).await {
        Ok(Ok(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(Err(err)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, serde::Deserialize)]
struct ReferencesQuery {
    guid: String,
    file_id: Option<i64>,
    limit: Option<usize>,
}

async fn references(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ReferencesQuery>,
) -> impl IntoResponse {
    let guid = q.guid.clone();
    let file_id = q.file_id;
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let index = state.index.clone();
    let project_root = state.paths.project_root.clone();

    match tokio::task::spawn_blocking(move || {
        index.references_enriched(&project_root, &guid, file_id, limit)
    })
    .await
    {
        Ok(Ok(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(Err(err)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

struct ReindexParams {
    full: bool,
    wait: bool,
    paths: Vec<String>,
}

fn parse_reindex(raw: &str) -> Result<ReindexParams, std::str::ParseBoolError> {
    let mut params = ReindexParams {
        full: false,
        wait: true,
        paths: Vec::new(),
    };
    for (key, value) in form_urlencoded::parse(raw.as_bytes()) {
        match key.as_ref() {
            "full" => params.full = value.parse()?,
            "wait" => params.wait = value.parse()?,
            "path" | "paths" => params.paths.push(value.into_owned()),
            _ => {}
        }
    }
    Ok(params)
}

async fn reindex(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> impl IntoResponse {
    if !is_authorized(&headers, &state.token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "unauthorized" })),
        )
            .into_response();
    }

    let Ok(ReindexParams { full, wait, paths }) = parse_reindex(raw.as_deref().unwrap_or_default())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "invalid full or wait flag"})),
        )
            .into_response();
    };

    let work = if full {
        Work::Full
    } else if paths.is_empty() {
        Work::Reconcile
    } else {
        Work::Paths(
            paths
                .iter()
                .map(|p| p.trim())
                .filter(|p| !p.is_empty())
                .map(|p| state.paths.project_root.join(p))
                .collect(),
        )
    };
    if !wait {
        let started = state.submit(work, None);
        return (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({ "ok": true, "started": started, "indexing": true })),
        )
            .into_response();
    }

    let (tx, rx) = tokio::sync::oneshot::channel();
    state.submit(work, Some(tx));
    match rx.await.unwrap_or_else(|err| Err(err.to_string())) {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

fn is_authorized(headers: &HeaderMap, token: &str) -> bool {
    let Some(value) = headers.get(axum::http::header::AUTHORIZATION) else {
        return false;
    };
    let Ok(value) = value.to_str() else {
        return false;
    };
    value == format!("Bearer {token}")
}

fn generate_token() -> String {
    let mut bytes = [0u8; 16];
    let mut rng = rand::rngs::OsRng;
    rng.try_fill_bytes(&mut bytes)
        .expect("OsRng should be available");
    hex::encode(bytes)
}

fn persist_token(index_dir: &std::path::Path, token: &str) -> anyhow::Result<()> {
    let path = index_dir.join("token");
    std::fs::write(path, token)?;
    Ok(())
}

fn persist_pid(index_dir: &std::path::Path) -> anyhow::Result<()> {
    let pid = std::process::id();
    let path = index_dir.join("pid");
    std::fs::write(path, pid.to_string())?;
    Ok(())
}

fn watch_message(result: notify::Result<notify::Event>, roots: &IndexPaths) -> Option<WatchMsg> {
    let event = match result {
        Ok(event) if event.need_rescan() => {
            eprintln!("watcher requested a rescan, reconciling all roots");
            return Some(WatchMsg::rescan());
        }
        Err(err) => {
            eprintln!("watcher error: {err}, reconciling all roots");
            return Some(WatchMsg::rescan());
        }
        Ok(event) if event.kind.is_access() => return None,
        Ok(event) => event,
    };
    // Keep both ends of renames, including paths that no longer exist.
    let mut paths = Vec::new();
    for path in event.paths {
        if path.starts_with(&roots.index_root_dir) {
            continue;
        }
        let in_scope = roots.scan_roots.iter().any(|root| path.starts_with(root));
        if (in_scope || path.parent() == Some(&roots.project_root))
            && matches!(
                path.file_name().and_then(|n| n.to_str()),
                Some(".gitignore" | ".ignore" | ".unity-asset-search-ignore")
            )
        {
            return Some(WatchMsg::rescan());
        }
        if in_scope {
            paths.push(path);
        }
    }
    (!paths.is_empty()).then_some(WatchMsg {
        paths,
        force_full: false,
    })
}

async fn watch_and_reindex(
    state: Arc<AppState>,
    debounce: Duration,
    full_scan_threshold: usize,
) -> anyhow::Result<()> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<WatchMsg>();

    let roots = state.paths.clone();
    let mut watcher = notify::recommended_watcher(move |res| {
        if let Some(msg) = watch_message(res, &roots) {
            let _ = tx.send(msg);
        }
    })?;
    for root in &state.paths.scan_roots {
        watcher.watch(root, notify::RecursiveMode::Recursive)?;
    }
    // A second registration could downgrade the recursive --scan-all watch.
    if !state.paths.scan_roots.contains(&state.paths.project_root) {
        watcher.watch(
            &state.paths.project_root,
            notify::RecursiveMode::NonRecursive,
        )?;
    }

    loop {
        let Some(first) = rx.recv().await else {
            return Ok(());
        };

        let mut pending = BTreeSet::new();
        let mut force_full = first.force_full;
        for p in first.paths {
            pending.insert(p);
        }

        let mut deadline = tokio::time::Instant::now() + debounce;
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            let sleep = tokio::time::sleep(deadline - now);
            tokio::pin!(sleep);
            tokio::select! {
                _ = &mut sleep => break,
                msg = rx.recv() => {
                    let Some(msg) = msg else { return Ok(()); };
                    force_full |= msg.force_full;
                    for p in msg.paths {
                        pending.insert(p);
                    }
                    deadline = tokio::time::Instant::now() + debounce;
                }
            }
        }

        let work = if force_full {
            Work::Reconcile
        } else if full_scan_threshold > 0 && pending.len() >= full_scan_threshold {
            eprintln!(
                "watch burst: {} paths >= {full_scan_threshold}, reconciling all roots",
                pending.len()
            );
            let _ = state.index.note_fallback("watch_full_scan_threshold");
            Work::ScanRoots
        } else {
            Work::Paths(pending)
        };
        state.submit(work, None);
    }
}

async fn reconcile_loop(state: Arc<AppState>, interval: Duration) {
    let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
    loop {
        ticker.tick().await;
        state.submit(Work::ScanRoots, None);
    }
}

impl WatchMsg {
    fn rescan() -> Self {
        Self {
            paths: Vec::new(),
            force_full: true,
        }
    }
}

#[derive(Debug)]
struct WatchMsg {
    paths: Vec<PathBuf>,
    force_full: bool,
}

#[cfg(test)]
mod tests;
