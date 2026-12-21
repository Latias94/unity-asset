use std::collections::BTreeSet;
use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::Body;
use axum::extract::{Query, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use clap::Parser;
use notify::Watcher as _;
use rand::TryRng;
use tower_http::trace::TraceLayer;

use unity_asset_search_index::registry::{register_endpoint, remove_endpoint};
use unity_asset_search_index::{
    IndexPaths, ReferenceDirection, SearchIndex, SearchIndexOptions, guid_for_asset_path,
};

#[derive(Debug, Parser)]
#[command(name = "unity-asset-search-daemon", version)]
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

    #[arg(long)]
    no_registry: bool,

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
    #[arg(long, default_value_t = 300_000)]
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
    listen_addr: SocketAddr,
    draining: AtomicBool,
    shutdown: tokio::sync::watch::Sender<bool>,
    watcher_healthy: AtomicBool,
    last_watcher_error: Mutex<Option<String>>,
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
    #[cfg(test)]
    fn new(index: SearchIndex, token: String, paths: IndexPaths) -> Arc<Self> {
        let (shutdown, _) = tokio::sync::watch::channel(false);
        Self::with_runtime(index, token, paths, ([127, 0, 0, 1], 9781).into(), shutdown)
    }

    fn with_runtime(
        index: SearchIndex,
        token: String,
        paths: IndexPaths,
        listen_addr: SocketAddr,
        shutdown: tokio::sync::watch::Sender<bool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            index,
            token,
            paths,
            queue: Mutex::default(),
            listen_addr,
            draining: AtomicBool::new(false),
            shutdown,
            watcher_healthy: AtomicBool::new(true),
            last_watcher_error: Mutex::new(None),
        })
    }

    fn queue_guard(&self) -> std::sync::MutexGuard<'_, ReindexQueue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_watcher_state(&self, healthy: bool, error: Option<String>) {
        self.watcher_healthy.store(healthy, Ordering::Relaxed);
        *self
            .last_watcher_error
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = error;
    }

    fn begin_shutdown(&self) {
        self.draining.store(true, Ordering::Relaxed);
        let _ = self.shutdown.send(true);
    }

    fn startup(self: &Arc<Self>, no_auto_reindex: bool) {
        if !no_auto_reindex {
            self.submit(Work::Reconcile, None);
        }
    }

    // Reserve the worker before spawning it. Submission and the transition to
    // idle share a lock so a request racing completion always has a consumer.
    fn submit(self: &Arc<Self>, work: Work, waiter: Option<Completion>) -> bool {
        let mut queue = self.queue_guard();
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
        let _run_guard = WorkerRunGuard {
            state: self.clone(),
        };
        let mut retry_delay = Duration::from_secs(1);
        loop {
            let state = self.clone();
            let work = batch.work;
            let result = match tokio::task::spawn_blocking(move || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work.run(&state)))
            })
            .await
            {
                Ok(Ok(Ok(()))) => Ok(()),
                Ok(Ok(Err(err))) => Err(format!("{err:#}")),
                Ok(Err(payload)) => Err(format!(
                    "reindex worker panicked: {}",
                    panic_message(payload.as_ref())
                )),
                Err(err) if err.is_panic() => Err(format!("reindex worker panicked: {err}")),
                Err(err) => Err(format!("reindex worker join failed: {err}")),
            };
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
            let mut queue = self.queue_guard();
            let Some(next) = queue.pending.take() else {
                return;
            };
            batch = next;
        }
    }
}

struct WorkerRunGuard {
    state: Arc<AppState>,
}

impl Drop for WorkerRunGuard {
    fn drop(&mut self) {
        let mut queue = self.state.queue_guard();
        queue.running = false;
        if let Some(batch) = queue.pending.take() {
            drop(queue);
            for waiter in batch.waiters {
                let _ = waiter.send(Err("reindex worker stopped".to_string()));
            }
        }
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|value| (*value).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic payload".to_string())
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
        extraction_limits: Default::default(),
    };
    let index = SearchIndex::open_or_create_with_options(&paths, options)?;
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    let listen_addr = listener.local_addr()?;

    let token = args.token.unwrap_or_else(generate_token);
    persist_token(&paths.index_root_dir, &token)?;
    persist_pid(&paths.index_root_dir)?;
    let mut endpoint_guard = persist_endpoint(
        &paths.index_root_dir,
        &EndpointDescriptor {
            version: 1,
            project_root: paths.project_root.clone(),
            instance_id: generate_token(),
            listen_addr: listen_addr.to_string(),
            token: token.clone(),
        },
    )?;
    if !args.no_registry {
        register_endpoint(
            &paths.project_root,
            &paths.index_root_dir,
            listen_addr.to_string(),
        )?;
        endpoint_guard.project_root = Some(paths.project_root.clone());
    }

    eprintln!(
        "unity-asset-search-daemon listening on {} (index: {}, token file: {})",
        listen_addr,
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

    let (shutdown, shutdown_rx) = tokio::sync::watch::channel(false);
    let state = AppState::with_runtime(index, token, paths, listen_addr, shutdown);
    state.startup(args.no_auto_reindex);

    if args.watch {
        let debounce = Duration::from_millis(args.watch_debounce_ms.max(100));
        let full_scan_threshold = args.watch_full_scan_threshold;
        let watch_state = state.clone();
        let watch_shutdown = shutdown_rx.clone();
        tokio::spawn(async move {
            supervise_watcher(watch_state, debounce, full_scan_threshold, watch_shutdown).await;
        });

        if args.watch_reconcile_interval_ms > 0 {
            let state = state.clone();
            let interval = Duration::from_millis(args.watch_reconcile_interval_ms);
            let shutdown = shutdown_rx.clone();
            tokio::spawn(async move {
                reconcile_loop(state, interval, shutdown).await;
            });
        }
    }

    let app_state = state.clone();
    let app = router(state);
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(app_state, shutdown_rx))
        .await?;
    drop(endpoint_guard);
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct EndpointDescriptor {
    version: u32,
    project_root: PathBuf,
    instance_id: String,
    listen_addr: String,
    token: String,
}

struct EndpointGuard {
    path: PathBuf,
    instance_id: String,
    project_root: Option<PathBuf>,
}

fn lock_endpoint(index_dir: &Path) -> std::io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(index_dir.join("endpoint.v1.lock"))?;
    file.lock()?;
    Ok(file)
}

impl Drop for EndpointGuard {
    fn drop(&mut self) {
        let Some(index_dir) = self.path.parent() else {
            return;
        };
        let Ok(_lock) = lock_endpoint(index_dir) else {
            return;
        };
        let Some(descriptor) = fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<EndpointDescriptor>(&bytes).ok())
        else {
            return;
        };
        if descriptor.instance_id != self.instance_id {
            return;
        }
        if let Some(project_root) = &self.project_root
            && let Err(error) = remove_endpoint(project_root, &self.path)
        {
            eprintln!("remove endpoint registry entry: {error}");
        }
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            match fs::remove_file(&self.path) {
                Ok(()) => return,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => return,
            }
        }
    }
}

fn persist_endpoint(
    index_dir: &Path,
    descriptor: &EndpointDescriptor,
) -> anyhow::Result<EndpointGuard> {
    let path = index_dir.join("endpoint.v1.json");
    let mut staged = tempfile::NamedTempFile::new_in(index_dir)?;
    restrict_owner_only(staged.as_file())?;
    serde_json::to_writer_pretty(staged.as_file_mut(), descriptor)?;
    staged.as_file().sync_all()?;
    let _lock = lock_endpoint(index_dir)?;
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match staged.persist(&path) {
            Ok(_) => break,
            Err(error)
                if error.error.kind() == std::io::ErrorKind::PermissionDenied
                    && !path.is_dir()
                    && Instant::now() < deadline =>
            {
                staged = error.file;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error.error.into()),
        }
    }
    Ok(EndpointGuard {
        path,
        instance_id: descriptor.instance_id.clone(),
        project_root: None,
    })
}

async fn shutdown_signal(state: Arc<AppState>, mut shutdown: tokio::sync::watch::Receiver<bool>) {
    tokio::select! {
        result = tokio::signal::ctrl_c() => {
            if let Err(error) = result {
                eprintln!("shutdown signal error: {error}");
            }
            state.begin_shutdown();
        }
        result = shutdown.changed() => {
            if result.is_ok() {
                state.begin_shutdown();
            }
        }
    }
}

fn router(state: Arc<AppState>) -> axum::Router {
    axum::Router::new()
        .route("/v1/health", get(health))
        .route("/v1/search", get(search))
        .route("/v1/status", get(status))
        .route("/v1/suggest", get(suggest))
        .route("/v1/references", get(references))
        .route("/v1/reindex", post(reindex))
        .route("/v1/shutdown", post(shutdown))
        .layer(TraceLayer::new_for_http())
        .layer(middleware::from_fn_with_state(state.clone(), authorize))
        .with_state(state)
}

const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

async fn bounded_json<T>(status: StatusCode, value: T) -> Response
where
    T: serde::Serialize + Send + 'static,
{
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
        let bytes = serde_json::to_vec(&value)?;
        anyhow::ensure!(
            bytes.len() <= MAX_RESPONSE_BYTES,
            "response exceeds maximum size of {MAX_RESPONSE_BYTES} bytes"
        );
        Ok(bytes)
    })
    .await;
    match result {
        Ok(Ok(bytes)) => Response::builder()
            .status(status)
            .header(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            )
            .body(Body::from(bytes))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
        Ok(Err(error)) => {
            immediate_error_response(StatusCode::PAYLOAD_TOO_LARGE, error.to_string())
        }
        Err(error) => {
            immediate_error_response(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
        }
    }
}

async fn error_json(status: StatusCode, message: String) -> Response {
    bounded_json(status, serde_json::json!({ "error": message })).await
}

fn immediate_error_response(status: StatusCode, message: String) -> Response {
    (status, Json(serde_json::json!({ "error": message }))).into_response()
}

async fn authorize(
    State(state): State<Arc<AppState>>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if request.headers().contains_key(header::ORIGIN) {
        return error_json(
            StatusCode::FORBIDDEN,
            "browser Origin requests are not allowed".to_string(),
        )
        .await;
    }
    if state.listen_addr.ip().is_loopback()
        && !valid_loopback_host(request.headers(), state.listen_addr.port())
    {
        return error_json(
            StatusCode::FORBIDDEN,
            "invalid loopback Host header".to_string(),
        )
        .await;
    }
    if !is_authorized(request.headers(), &state.token) {
        return error_json(StatusCode::UNAUTHORIZED, "unauthorized".to_string()).await;
    }
    next.run(request).await
}

fn valid_loopback_host(headers: &HeaderMap, listen_port: u16) -> bool {
    let mut hosts = headers.get_all(header::HOST).iter();
    let Some(host) = hosts.next().and_then(|value| value.to_str().ok()) else {
        return false;
    };
    if hosts.next().is_some() {
        return false;
    }
    if let Ok(addr) = host.parse::<SocketAddr>() {
        return addr.ip().is_loopback() && addr.port() == listen_port;
    }
    if let Some(ipv6) = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
    {
        return ipv6.parse::<Ipv6Addr>().is_ok_and(|ip| ip.is_loopback());
    }
    host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut diff = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        diff |= usize::from(left.get(index).copied().unwrap_or_default())
            ^ usize::from(right.get(index).copied().unwrap_or_default());
    }
    diff == 0
}

#[derive(Debug, serde::Serialize)]
struct HealthResponse {
    ok: bool,
    api_version: u32,
    version: &'static str,
}

async fn health() -> Response {
    bounded_json(
        StatusCode::OK,
        HealthResponse {
            ok: true,
            api_version: 1,
            version: env!("CARGO_PKG_VERSION"),
        },
    )
    .await
}

#[derive(Debug, serde::Deserialize)]
struct SearchQuery {
    q: String,
    limit: Option<usize>,
}

async fn search(State(state): State<Arc<AppState>>, Query(q): Query<SearchQuery>) -> Response {
    let limit = q.limit.unwrap_or(20).clamp(1, 200);
    let index = state.index.clone();
    let project_root = state.paths.project_root.clone();
    let query = q.q.clone();
    match tokio::task::spawn_blocking(move || index.search_enriched(&project_root, &query, limit))
        .await
    {
        Ok(Ok(resp)) => bounded_json(StatusCode::OK, resp).await,
        Ok(Err(err)) => error_json(StatusCode::BAD_REQUEST, err.to_string()).await,
        Err(err) => error_json(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).await,
    }
}

async fn status(State(state): State<Arc<AppState>>) -> Response {
    let index = state.index.clone();
    match tokio::task::spawn_blocking(move || index.status()).await {
        Ok(Ok(mut resp)) => {
            resp.indexing |= state.queue_guard().running;
            resp.watcher_healthy = state.watcher_healthy.load(Ordering::Relaxed);
            resp.last_watcher_error = state
                .last_watcher_error
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            bounded_json(StatusCode::OK, resp).await
        }
        Ok(Err(err)) => error_json(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).await,
        Err(err) => error_json(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).await,
    }
}

#[derive(Debug, serde::Deserialize)]
struct SuggestQuery {
    prefix: Option<String>,
    limit: Option<usize>,
}

async fn suggest(State(state): State<Arc<AppState>>, Query(q): Query<SuggestQuery>) -> Response {
    let prefix = q.prefix.unwrap_or_default();
    let limit = q.limit.unwrap_or(10).clamp(1, 50);
    let index = state.index.clone();
    match tokio::task::spawn_blocking(move || index.suggest(&prefix, limit)).await {
        Ok(Ok(resp)) => bounded_json(StatusCode::OK, resp).await,
        Ok(Err(err)) => error_json(StatusCode::BAD_REQUEST, err.to_string()).await,
        Err(err) => error_json(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).await,
    }
}

#[derive(Debug, serde::Deserialize)]
struct ReferencesQuery {
    guid: Option<String>,
    path: Option<String>,
    file_id: Option<i64>,
    limit: Option<usize>,
    cursor: Option<String>,
    direction: Option<String>,
    include_self: Option<bool>,
}

async fn references(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ReferencesQuery>,
) -> Response {
    let file_id = q.file_id;
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let cursor = q.cursor.clone();
    let direction = match q.direction.as_deref().unwrap_or("incoming") {
        "incoming" => ReferenceDirection::Incoming,
        "outgoing" => ReferenceDirection::Outgoing,
        _ => {
            return error_json(
                StatusCode::BAD_REQUEST,
                "unknown reference direction".to_string(),
            )
            .await;
        }
    };
    let index = state.index.clone();
    let project_root = state.paths.project_root.clone();

    match tokio::task::spawn_blocking(move || {
        let guid = match (q.guid, q.path) {
            (Some(guid), _) => guid,
            (None, Some(path)) => guid_for_asset_path(&project_root, &path)?,
            (None, None) => anyhow::bail!("guid or path is required"),
        };
        index.references_enriched_paginated_with_self(
            &project_root,
            &guid,
            file_id,
            limit,
            cursor.as_deref(),
            direction,
            q.include_self,
        )
    })
    .await
    {
        Ok(Ok(resp)) => bounded_json(StatusCode::OK, resp).await,
        Ok(Err(err)) => error_json(StatusCode::BAD_REQUEST, err.to_string()).await,
        Err(err) => error_json(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).await,
    }
}

async fn shutdown(State(state): State<Arc<AppState>>) -> Response {
    state.begin_shutdown();
    bounded_json(
        StatusCode::OK,
        serde_json::json!({ "ok": true, "shutting_down": true }),
    )
    .await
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

async fn reindex(State(state): State<Arc<AppState>>, RawQuery(raw): RawQuery) -> Response {
    let Ok(ReindexParams { full, wait, paths }) = parse_reindex(raw.as_deref().unwrap_or_default())
    else {
        return error_json(
            StatusCode::BAD_REQUEST,
            "invalid full or wait flag".to_string(),
        )
        .await;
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
    if wait && state.draining.load(Ordering::Relaxed) {
        return error_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "daemon is draining".to_string(),
        )
        .await;
    }
    if !wait {
        let started = state.submit(work, None);
        return bounded_json(
            StatusCode::ACCEPTED,
            serde_json::json!({ "ok": true, "started": started, "indexing": true }),
        )
        .await;
    }

    let (tx, rx) = tokio::sync::oneshot::channel();
    state.submit(work, Some(tx));
    match rx.await.unwrap_or_else(|err| Err(err.to_string())) {
        Ok(()) => bounded_json(StatusCode::OK, serde_json::json!({ "ok": true })).await,
        Err(err) => error_json(StatusCode::INTERNAL_SERVER_ERROR, err).await,
    }
}

fn is_authorized(headers: &HeaderMap, token: &str) -> bool {
    let Some(value) = headers.get(axum::http::header::AUTHORIZATION) else {
        return false;
    };
    let Ok(value) = value.to_str() else {
        return false;
    };
    let mut expected = b"Bearer ".to_vec();
    expected.extend_from_slice(token.as_bytes());
    constant_time_eq(value.as_bytes(), &expected)
}

fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    let mut rng = rand::rngs::SysRng;
    rng.try_fill_bytes(&mut bytes)
        .expect("SysRng should be available");
    hex::encode(bytes)
}

#[cfg(unix)]
fn restrict_owner_only(file: &fs::File) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn restrict_owner_only(_file: &fs::File) -> std::io::Result<()> {
    Ok(())
}

fn persist_token(index_dir: &std::path::Path, token: &str) -> anyhow::Result<()> {
    use std::io::Write;
    let path = index_dir.join("token");
    let mut staged = tempfile::NamedTempFile::new_in(index_dir)?;
    restrict_owner_only(staged.as_file())?;
    staged.as_file_mut().write_all(token.as_bytes())?;
    staged.as_file().sync_all()?;
    staged.persist(&path).map_err(|error| error.error)?;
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
            eprintln!("watcher error: {err}, restarting watcher");
            return Some(WatchMsg {
                paths: Vec::new(),
                force_full: true,
                error: Some(err.to_string()),
            });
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
        error: None,
    })
}

async fn watch_and_reindex(
    state: Arc<AppState>,
    debounce: Duration,
    full_scan_threshold: usize,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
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
    state.set_watcher_state(true, None);
    state.submit(Work::ScanRoots, None);

    loop {
        let first = tokio::select! {
            _ = shutdown.changed() => return Ok(()),
            message = rx.recv() => message,
        };
        let Some(first) = first else { return Ok(()) };
        if let Some(error) = first.error {
            return Err(anyhow::anyhow!(error));
        }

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
                _ = shutdown.changed() => return Ok(()),
                msg = rx.recv() => {
                    let Some(msg) = msg else { return Ok(()); };
                    if let Some(error) = msg.error {
                        return Err(anyhow::anyhow!(error));
                    }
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

async fn supervise_watcher(
    state: Arc<AppState>,
    debounce: Duration,
    full_scan_threshold: usize,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let mut retry_delay = Duration::from_millis(250);
    loop {
        state.set_watcher_state(false, None);
        let result = watch_and_reindex(
            state.clone(),
            debounce,
            full_scan_threshold,
            shutdown.clone(),
        )
        .await;
        if result.is_ok() {
            return;
        }
        let error = result.err().map(|error| error.to_string());
        state.set_watcher_state(false, error);
        tokio::select! {
            _ = shutdown.changed() => return,
            _ = tokio::time::sleep(retry_delay) => {}
        }
        retry_delay = (retry_delay * 2).min(Duration::from_secs(2));
    }
}

async fn reconcile_loop(
    state: Arc<AppState>,
    interval: Duration,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
    loop {
        tokio::select! {
            _ = shutdown.changed() => return,
            _ = ticker.tick() => { state.submit(Work::ScanRoots, None); },
        }
    }
}

impl WatchMsg {
    fn rescan() -> Self {
        Self {
            paths: Vec::new(),
            force_full: true,
            error: None,
        }
    }
}

#[derive(Debug)]
struct WatchMsg {
    paths: Vec<PathBuf>,
    force_full: bool,
    error: Option<String>,
}

#[cfg(test)]
mod tests;
