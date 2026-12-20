use super::{ApiClient, Args, fetch_json};
use anyhow::{Context, Result, bail, ensure};
use reqwest::Method;
use serde_json::{Value, json};
use std::{
    env,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::time::{sleep, timeout};
use unity_asset_search_core::registry::normalize_path;

#[derive(Debug, clap::Subcommand)]
pub enum DaemonCommand {
    /// Reuse this project's healthy daemon or start it.
    Ensure(StartOptions),
    /// Start a new daemon, failing if one is already running.
    Start(StartOptions),
    Stop,
    Status,
}

#[derive(Debug, clap::Args)]
pub struct StartOptions {
    #[arg(long, default_value = "127.0.0.1:0")]
    listen: SocketAddr,
    #[arg(long)]
    no_watch: bool,
    #[arg(long, visible_alias = "search-everything")]
    everything: bool,
    #[arg(long)]
    no_auto_reindex: bool,
    #[arg(long)]
    no_registry: bool,
    #[arg(long)]
    daemon_bin: Option<PathBuf>,
    #[arg(long, default_value_t = 15_000)]
    wait_ms: u64,
}

async fn probe(client: &ApiClient, project: &Path) -> Result<Option<Value>> {
    if client.token.is_none()
        && client.endpoint_path.is_none()
        && client.base_url == super::DEFAULT_URL
    {
        return Ok(None);
    }
    let health = fetch_json(
        client
            .request(Method::GET, "/v1/health")
            .timeout(Duration::from_secs(2)),
        "GET /v1/health",
    )
    .await;
    let health = match health {
        Ok(value) => value,
        Err(err)
            if err
                .downcast_ref::<reqwest::Error>()
                .is_some_and(|e| e.is_connect() || e.is_timeout()) =>
        {
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    ensure!(health["ok"] == true, "daemon health check failed");
    let status = fetch_json(
        client
            .request(Method::GET, "/v1/status")
            .timeout(Duration::from_secs(2)),
        "GET /v1/status",
    )
    .await?;
    let root = status["project_root"]
        .as_str()
        .context("missing daemon project root")?;
    if normalize_path(Path::new(root)) != normalize_path(project) {
        return Ok(None);
    }
    Ok(Some(
        json!({"running":true,"started":false,"url":client.base_url,"health":health,"status":status}),
    ))
}

pub async fn run(args: &Args, client: &ApiClient, command: &DaemonCommand) -> Result<Value> {
    let project = args
        .project_root()?
        .canonicalize()
        .context("open project root")?;
    let running = probe(client, &project).await?;
    match command {
        DaemonCommand::Status => Ok(running.unwrap_or_else(|| json!({"running":false}))),
        DaemonCommand::Stop => {
            ensure!(running.is_some(), "daemon is already stopped");
            let result = fetch_json(
                client
                    .request(Method::POST, "/v1/shutdown")
                    .timeout(Duration::from_secs(5)),
                "POST /v1/shutdown",
            )
            .await?;
            ensure!(
                result["shutting_down"] == true,
                "daemon did not acknowledge shutdown"
            );
            timeout(Duration::from_secs(5), async {
                loop {
                    let removed = client.endpoint_path.as_ref().is_none_or(|p| !p.exists());
                    if removed
                        && (client.endpoint_path.is_some()
                            || client
                                .request(Method::GET, "/v1/health")
                                .timeout(Duration::from_millis(250))
                                .send()
                                .await
                                .is_err())
                    {
                        break;
                    }
                    sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .context("timed out waiting for daemon shutdown")?;
            Ok(json!({"ok":true,"running":false,"shutting_down":true}))
        }
        DaemonCommand::Start(options) | DaemonCommand::Ensure(options) => {
            if let Some(status) = running {
                ensure!(
                    matches!(command, DaemonCommand::Ensure(_)),
                    "daemon is already running, use daemon stop first"
                );
                return Ok(status);
            }
            launch(options, &project, args.index_dir.as_deref()).await
        }
    }
}

// Windows can inherit the caller's pipe handles even when the new standard
// streams are NUL. Keeping the original write ends open blocks readers at EOF.
#[cfg(windows)]
fn detach_standard_handles() -> std::io::Result<()> {
    use std::os::windows::io::{AsRawHandle, RawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetHandleInformation(handle: RawHandle, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 1;
    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        if handle.is_null() || handle as isize == -1 {
            continue;
        }
        // SAFETY: std owns these handles for the process lifetime. Only their
        // inheritance flag is cleared, and the CLI spawns no other children.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

fn spawn(options: &StartOptions, project: &Path, index: Option<&Path>) -> Result<Child> {
    let binary = match &options.daemon_bin {
        Some(binary) => binary.clone(),
        None => env::current_exe()?.with_file_name(format!(
            "unity-asset-search-daemon{}",
            env::consts::EXE_SUFFIX
        )),
    };
    let mut cmd = Command::new(&binary);
    cmd.arg("--project-root")
        .arg(project)
        .arg("--listen")
        .arg(options.listen.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(index) = index {
        cmd.arg("--index-dir").arg(index);
    }
    if !options.no_watch {
        cmd.arg("--watch");
    }
    if options.everything {
        cmd.arg("--search-everything");
    }
    if options.no_auto_reindex {
        cmd.arg("--no-auto-reindex");
    }
    if options.no_registry {
        cmd.arg("--no-registry");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        detach_standard_handles()?;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .with_context(|| format!("spawn {}", binary.display()))
}

async fn launch(options: &StartOptions, project: &Path, index: Option<&Path>) -> Result<Value> {
    let dir = index.map(Path::to_owned).unwrap_or_else(|| {
        if project.join("Library").is_dir() {
            project.join("Library/unity-asset-search")
        } else {
            project.join(".unity-asset-search")
        }
    });
    let endpoint = dir.join("endpoint.v1.json");
    let mut child = spawn(options, project, index)?;
    let ready = timeout(Duration::from_millis(options.wait_ms), async {
        loop {
            if let Some(exit) = child.try_wait()? {
                bail!("daemon exited during startup ({exit})");
            }
            if endpoint.is_file()
                && let Ok(client) = ApiClient::connect(Some(endpoint.clone()), None, None, None)
                && let Ok(Some(mut status)) = probe(&client, project).await
            {
                status["started"] = true.into();
                return Ok(status);
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    if let Ok(Ok(value)) = ready {
        return Ok(value);
    }
    let _ = child.kill();
    let _ = child.wait();
    ready.context("timed out waiting for daemon startup")?
}
