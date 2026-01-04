//! HTTP API 服务器
//!
//! 使用 HTTP 替代 Unix socket 作为 IPC 机制。

use crate::ipc::protocol::ServerResponse;
use crate::ipc::control::DaemonCommand;
use crate::process::manager::ProcessManager;
use anyhow::{Context, Result};
use axum::{
    extract::{Path, Query, State},
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::time::{sleep, Duration};
use tokio::sync::{mpsc, Mutex, oneshot, watch};
use tracing::{debug, error, info, warn};

/// HTTP 服务器
pub struct HttpServer {
    bind_addr: String,
}

#[derive(Clone)]
struct AppState {
    pm: Arc<Mutex<ProcessManager>>,
    cmd_tx: mpsc::Sender<DaemonCommand>,
}

impl HttpServer {
    /// 创建新的 HTTP 服务器
    pub fn new(bind_addr: String) -> Result<Self> {
        Ok(Self { bind_addr })
    }

    pub fn bind_addr(&self) -> &str {
        &self.bind_addr
    }

    /// 运行服务器
    pub async fn run(
        &self,
        process_manager: Arc<Mutex<ProcessManager>>,
        cmd_tx: mpsc::Sender<DaemonCommand>,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> Result<()> {
        let state = AppState { pm: process_manager, cmd_tx };

        // 构建路由
        let app = Router::new()
            .route("/status", get(get_all_status))
            .route("/status/:name", get(get_single_status))
            .route("/logs/:name", get(get_logs))
            .route("/ws/logs/:name", get(ws_logs))
            .route("/wait-for-up/:name", get(wait_for_up))
            .route("/wait-for-down/:name", get(wait_for_down))
            .route("/start/:name", post(start_process))
            .route("/stop/:name", post(stop_process))
            .route("/restart/:name", post(restart_process))
            .route("/signal/:name/:signal", post(send_signal))
            .route("/reload", post(reload_config))
            .route("/shutdown", post(shutdown))
            .with_state(state);

        // 绑定地址
        let addr: SocketAddr = self.bind_addr.parse()?;
        info!("HTTP server listening on: {}", addr);

        // 启动服务器
        let listener = tokio::net::TcpListener::bind(addr).await?;
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                while !*shutdown_rx.borrow() {
                    if shutdown_rx.changed().await.is_err() {
                        break;
                    }
                }
            })
            .await?;

        Ok(())
    }
}

/// 处理所有进程状态查询
async fn get_all_status(
    State(state): State<AppState>,
) -> impl IntoResponse {
    let manager = state.pm.lock().await;

    let statuses: Vec<crate::ipc::protocol::ProcessStatus> = manager.get_all_instances().iter()
        .map(|instance| {
            crate::ipc::protocol::ProcessStatus {
                name: instance.name.clone(),
                pid: instance.pid_u32(),
                state: instance.state.as_str().to_string(),
                uptime: instance.formatted_uptime(),
                restarts: instance.restart_count,
                last_crash: instance.last_crash_time.map(|t| t.to_rfc3339()),
            }
        })
        .collect();
    Json(ServerResponse::ProcessStatus(statuses))
}

/// 处理单个进程状态查询
async fn get_single_status(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> impl IntoResponse {
    let manager = state.pm.lock().await;

    if let Some(state) = manager.get_status(&name) {
        if let Some(instance) = manager.get_instance(&name) {
            Json(ServerResponse::ProcessStatus(vec![
                crate::ipc::protocol::ProcessStatus {
                    name,
                    pid: instance.pid_u32(),
                    state: state.as_str().to_string(),
                    uptime: instance.formatted_uptime(),
                    restarts: instance.restart_count,
                    last_crash: instance.last_crash_time.map(|t| t.to_rfc3339()),
                }
            ]))
        } else {
            Json(ServerResponse::Error(format!("Process instance not found: {}", name)))
        }
    } else {
        Json(ServerResponse::Error(format!("Process not found: {}", name)))
    }
}

#[derive(Debug, Deserialize)]
struct LogsQuery {
    lines: Option<usize>,
    follow: Option<bool>,
}

async fn read_last_lines(path: &PathBuf, lines: usize) -> Result<String> {
    let content = match tokio::fs::read_to_string(path).await {
        Ok(c) => c,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            // Log file may not exist yet (e.g., process hasn't started or redirection not set up).
            return Ok(String::new());
        }
        Err(e) => return Err(e.into()),
    };
    if lines == 0 {
        return Ok(content);
    }

    let mut picked: Vec<&str> = content.lines().rev().take(lines).collect();
    picked.reverse();

    let mut out = picked.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    Ok(out)
}

/// 获取进程日志（HTTP：返回最后 N 行，不支持持续流）
async fn get_logs(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(query): Query<LogsQuery>,
) -> impl IntoResponse {
    let lines = query.lines.unwrap_or(100);
    let follow = query.follow.unwrap_or(false);

    if follow {
        return Json(ServerResponse::Error(
            "HTTP logs endpoint does not support follow; use WebSocket /ws/logs/:name".to_string(),
        ));
    }

    let manager = state.pm.lock().await;
    let instance = match manager.get_instance(&name) {
        Some(i) => i,
        None => return Json(ServerResponse::Error(format!("Process not found: {}", name))),
    };

    let log_path = match &instance.config.log_path {
        Some(p) => p.clone(),
        None => {
            return Json(ServerResponse::Error(format!(
                "log_path is not configured for process: {}",
                name
            )))
        }
    };

    match read_last_lines(&log_path, lines).await {
        Ok(text) => Json(ServerResponse::LogData(text)),
        Err(e) => Json(ServerResponse::Error(format!("Failed to read log file {:?}: {}", log_path, e))),
    }
}

async fn ws_logs(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(query): Query<LogsQuery>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| ws_logs_inner(socket, state.pm, name, query))
}

async fn ws_logs_inner(
    mut socket: WebSocket,
    pm: Arc<Mutex<ProcessManager>>,
    name: String,
    query: LogsQuery,
) {
    let lines = query.lines.unwrap_or(100);

    let log_path = {
        let manager = pm.lock().await;
        match manager.get_instance(&name).and_then(|i| i.config.log_path.clone()) {
            Some(p) => p,
            None => {
                let _ = futures_util::SinkExt::send(
                    &mut socket,
                    Message::Text(format!(
                        "Error: log_path is not configured for process: {}\n",
                        name
                    )),
                )
                .await;
                let _ = futures_util::SinkExt::send(&mut socket, Message::Close(None)).await;
                return;
            }
        }
    };

    // 先发最后 N 行
    match read_last_lines(&log_path, lines).await {
        Ok(text) => {
            if !text.is_empty() {
                if futures_util::SinkExt::send(&mut socket, Message::Text(text))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }
        Err(e) => {
            let _ = futures_util::SinkExt::send(
                &mut socket,
                Message::Text(format!("Error: failed to read {:?}: {}\n", log_path, e)),
            )
            .await;
            let _ = futures_util::SinkExt::send(&mut socket, Message::Close(None)).await;
            return;
        }
    }

    // 进入 follow 模式：轮询文件新增内容并推送
    // 注意：tokio 的 OpenOptions 中 create(true) 需要 write/append 权限。
    // 我们希望 follow 只读打开；若文件不存在，则先创建空文件再只读打开。
    let mut file = match tokio::fs::OpenOptions::new().read(true).open(&log_path).await {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Err(e2) = tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path)
                .await
            {
                let _ = futures_util::SinkExt::send(
                    &mut socket,
                    Message::Text(format!("Error: failed to create {:?}: {}\n", log_path, e2)),
                )
                .await;
                let _ = futures_util::SinkExt::send(&mut socket, Message::Close(None)).await;
                return;
            }

            match tokio::fs::OpenOptions::new().read(true).open(&log_path).await {
                Ok(f) => f,
                Err(e3) => {
                    let _ = futures_util::SinkExt::send(
                        &mut socket,
                        Message::Text(format!("Error: failed to open {:?}: {}\n", log_path, e3)),
                    )
                    .await;
                    let _ = futures_util::SinkExt::send(&mut socket, Message::Close(None)).await;
                    return;
                }
            }
        }
        Err(e) => {
            let _ = futures_util::SinkExt::send(
                &mut socket,
                Message::Text(format!("Error: failed to open {:?}: {}\n", log_path, e)),
            )
            .await;
            let _ = futures_util::SinkExt::send(&mut socket, Message::Close(None)).await;
            return;
        }
    };

    let mut offset = match file.metadata().await {
        Ok(m) => m.len(),
        Err(_) => 0,
    };

    loop {
        // 若客户端关闭连接，send 会失败
        if file.seek(std::io::SeekFrom::Start(offset)).await.is_err() {
            sleep(Duration::from_millis(250)).await;
            continue;
        }

        let mut buf = vec![0u8; 8192];
        match file.read(&mut buf).await {
            Ok(0) => {
                sleep(Duration::from_millis(250)).await;
            }
            Ok(n) => {
                offset += n as u64;
                let chunk = String::from_utf8_lossy(&buf[..n]).to_string();
                if futures_util::SinkExt::send(&mut socket, Message::Text(chunk))
                    .await
                    .is_err()
                {
                    break;
                }
            }
            Err(_) => {
                sleep(Duration::from_millis(250)).await;
            }
        }
    }
}

/// 处理启动请求
async fn start_process(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> impl IntoResponse {
    let pm = state.pm.clone();
    let name_bg = name.clone();

    tokio::spawn(async move {
        if let Err(e) = start_with_deps_background(pm, &name_bg).await {
            error!("Background start failed for {}: {}", name_bg, e);
        }
    });

    Json(ServerResponse::Ok(format!("Start requested for {}", name)))
}

/// 处理停止请求
async fn stop_process(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> impl IntoResponse {
    let pm = state.pm.clone();
    let name_bg = name.clone();

    tokio::spawn(async move {
        if let Err(e) = stop_with_dependents_background(pm, &name_bg).await {
            error!("Background stop failed for {}: {}", name_bg, e);
        }
    });

    Json(ServerResponse::Ok(format!("Stop requested for {}", name)))
}

async fn start_with_deps_background(pm: Arc<Mutex<ProcessManager>>, root: &str) -> Result<()> {
    let order = match collect_dependency_start_order(pm.clone(), root).await {
        Ok(v) => v,
        Err(e) => {
            // Ensure deps-missing gets reflected.
            let mut manager = pm.lock().await;
            manager.refresh_deps_missing();
            return Err(e);
        }
    };

    info!("Start requested; resolved order for {}: {:?}", root, order);

    for name in order {
        // Start (short lock), then ready-check (no lock).
        let ready_check = {
            let mut manager = pm.lock().await;
            let state = manager
                .get_status(&name)
                .ok_or_else(|| anyhow::anyhow!("Process not found: {}", name))?;

            if state != crate::process::instance::ProcessState::Up {
                manager
                    .start_process(&name)
                    .await
                    .with_context(|| format!("Failed to start {}", name))?;
            }

            manager
                .get_instance(&name)
                .and_then(|i| i.config.ready_check.clone())
        };

        if let Some(check) = ready_check {
            crate::process::readycheck::ReadyCheckExecutor::wait_until_ready(&check, &name)
                .await
                .with_context(|| format!("Ready check failed for {}", name))?;
        }
    }

    Ok(())
}

async fn collect_dependency_start_order(
    pm: Arc<Mutex<ProcessManager>>,
    root: &str,
) -> Result<Vec<String>> {
    let mut visited: HashSet<String> = HashSet::new();
    let mut visiting: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();

    // (node, expanded)
    let mut stack: Vec<(String, bool)> = vec![(root.to_string(), false)];

    while let Some((node, expanded)) = stack.pop() {
        if expanded {
            visiting.remove(&node);
            if visited.insert(node.clone()) {
                out.push(node);
            }
            continue;
        }

        if visited.contains(&node) {
            continue;
        }
        if visiting.contains(&node) {
            anyhow::bail!("Dependency cycle detected at {}", node);
        }

        visiting.insert(node.clone());
        stack.push((node.clone(), true));

        let deps = {
            let manager = pm.lock().await;
            let inst = manager
                .get_instance(&node)
                .ok_or_else(|| anyhow::anyhow!("Process not found: {}", node))?;
            inst.config.depends_on.clone()
        };

        // Push in reverse to preserve original order.
        for dep in deps.into_iter().rev() {
            stack.push((dep, false));
        }
    }

    Ok(out)
}

async fn stop_with_dependents_background(pm: Arc<Mutex<ProcessManager>>, root: &str) -> Result<()> {
    let graph = {
        let manager = pm.lock().await;
        let mut g: HashMap<String, Vec<String>> = HashMap::new();
        for inst in manager.get_all_instances() {
            g.insert(inst.name.clone(), inst.config.depends_on.clone());
        }
        g
    };

    if !graph.contains_key(root) {
        anyhow::bail!("Process not found: {}", root);
    }

    // Reverse edges: dependency -> dependents
    let mut dependents_map: HashMap<String, Vec<String>> = HashMap::new();
    for (proc, deps) in &graph {
        for dep in deps {
            dependents_map.entry(dep.clone()).or_default().push(proc.clone());
        }
    }

    // Postorder collect dependents.
    let mut visited: HashSet<String> = HashSet::new();
    let mut dependents_post: Vec<String> = Vec::new();
    fn dfs_post(
        node: &str,
        dependents_map: &HashMap<String, Vec<String>>,
        visited: &mut HashSet<String>,
        out: &mut Vec<String>,
    ) {
        if !visited.insert(node.to_string()) {
            return;
        }
        if let Some(children) = dependents_map.get(node) {
            for child in children {
                dfs_post(child, dependents_map, visited, out);
                out.push(child.clone());
            }
        }
    }

    dfs_post(root, &dependents_map, &mut visited, &mut dependents_post);

    for name in dependents_post.into_iter().chain(std::iter::once(root.to_string())) {
        stop_one_background(pm.clone(), &name).await?;
    }

    Ok(())
}

async fn stop_one_background(pm: Arc<Mutex<ProcessManager>>, name: &str) -> Result<()> {
    let Some((pid, post_exec, pid_file)) = ({
        let mut manager = pm.lock().await;
        manager.begin_stop(name)?
    }) else {
        return Ok(());
    };

    // SIGTERM then wait up to 10s
    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGTERM)
        .with_context(|| format!("Failed to send SIGTERM to {}", name))?;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut stopped = false;
    let mut interval = tokio::time::interval(Duration::from_millis(100));

    while tokio::time::Instant::now() < deadline {
        interval.tick().await;
        match nix::sys::signal::kill(pid, None) {
            Ok(_) => {}
            Err(nix::errno::Errno::ESRCH) => {
                stopped = true;
                break;
            }
            Err(e) => {
                warn!("Error checking process {}: {:?}", name, e);
                break;
            }
        }
    }

    if !stopped {
        warn!("Process {} did not exit gracefully, sending SIGKILL", name);
        let _ = nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGKILL);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    if let Some(cmd) = post_exec {
        let exec = crate::process::executor::Executor::new();
        if let Err(e) = exec.execute_hook(&cmd).await {
            warn!("PostExec hook failed for {}: {}", name, e);
        }
    }

    {
        let mut manager = pm.lock().await;
        manager.finish_stop(name)?;
    }

    // PID file cleanup is best-effort and should not prevent completion.
    if let Err(e) = std::fs::remove_file(&pid_file) {
        debug!("Best-effort PID file cleanup failed for {}: {}", name, e);
    }

    Ok(())
}

/// 处理重启请求
async fn restart_process(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> impl IntoResponse {
    let pm = state.pm.clone();
    let name_bg = name.clone();

    tokio::spawn(async move {
        // Keep restart semantics scoped to the target process (do not stop dependents).
        if let Err(e) = stop_one_background(pm.clone(), &name_bg).await {
            error!("Background restart: stop failed for {}: {}", name_bg, e);
            return;
        }
        if let Err(e) = start_with_deps_background(pm, &name_bg).await {
            error!("Background restart: start failed for {}: {}", name_bg, e);
        }
    });

    Json(ServerResponse::Ok(format!("Restart requested for {}", name)))
}

/// 处理信号发送请求
async fn send_signal(
    State(state): State<AppState>,
    Path((name, signal)): Path<(String, String)>,
) -> impl IntoResponse {
    let mut manager = state.pm.lock().await;
    match manager.send_signal(&name, &signal).await {
        Ok(_) => {
            info!("Sent {} to {}", signal, name);
            Json(ServerResponse::Ok(format!("Sent {} to {}", signal, name)))
        }
        Err(e) => {
            error!("Failed to send signal to {}: {}", name, e);
            Json(ServerResponse::Error(e.to_string()))
        }
    }
}

/// 处理配置重载请求
async fn reload_config(
    State(state): State<AppState>,
) -> impl IntoResponse {
    info!("Config reload requested");

    // Non-blocking: enqueue reload and return immediately.
    // Use a oneshot for backwards compatibility; we intentionally don't await it.
    let (tx, _rx) = oneshot::channel();
    if state.cmd_tx.send(DaemonCommand::Reload { reply: tx }).await.is_err() {
        return Json(ServerResponse::Error("Daemon command channel closed".to_string()));
    }

    Json(ServerResponse::Ok("Reload requested".to_string()))
}

/// 处理关闭请求
async fn shutdown(
    State(state): State<AppState>,
) -> impl IntoResponse {
    info!("Shutdown requested");

    let (tx, rx) = oneshot::channel();
    if state.cmd_tx.send(DaemonCommand::Shutdown { reply: tx }).await.is_err() {
        return Json(ServerResponse::Error("Daemon command channel closed".to_string()));
    }

    // 只等待确认信号，进程停止在后台继续完成
    let _ = tokio::time::timeout(Duration::from_secs(5), rx).await;
    Json(ServerResponse::Ok("Shutting down".to_string()))
}

#[derive(Debug, Deserialize)]
struct WaitQuery {
    timeout_secs: Option<u64>,
}

async fn wait_for_up(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(query): Query<WaitQuery>,
) -> impl IntoResponse {
    let timeout = Duration::from_secs(query.timeout_secs.unwrap_or(30));

    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let status = {
            let manager = state.pm.lock().await;
            manager.get_status(&name)
        };

        let Some(status) = status else {
            return Json(ServerResponse::WaitResult {
                name,
                ok: false,
                state: "not-found".to_string(),
                message: "Process not found".to_string(),
            });
        };

        if status == crate::process::instance::ProcessState::Up {
            return Json(ServerResponse::WaitResult {
                name,
                ok: true,
                state: "up".to_string(),
                message: "Reached up".to_string(),
            });
        }

        if status == crate::process::instance::ProcessState::DepsMissing {
            return Json(ServerResponse::WaitResult {
                name,
                ok: false,
                state: "deps-missing".to_string(),
                message: "Missing dependencies".to_string(),
            });
        }

        if tokio::time::Instant::now() >= deadline {
            return Json(ServerResponse::WaitResult {
                name,
                ok: false,
                state: status.as_str().to_string(),
                message: "Timeout".to_string(),
            });
        }

        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn wait_for_down(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(query): Query<WaitQuery>,
) -> impl IntoResponse {
    let timeout = Duration::from_secs(query.timeout_secs.unwrap_or(30));

    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let status = {
            let manager = state.pm.lock().await;
            manager.get_status(&name)
        };

        let Some(status) = status else {
            return Json(ServerResponse::WaitResult {
                name,
                ok: false,
                state: "not-found".to_string(),
                message: "Process not found".to_string(),
            });
        };

        if status == crate::process::instance::ProcessState::Down {
            return Json(ServerResponse::WaitResult {
                name,
                ok: true,
                state: "down".to_string(),
                message: "Reached down".to_string(),
            });
        }

        if tokio::time::Instant::now() >= deadline {
            return Json(ServerResponse::WaitResult {
                name,
                ok: false,
                state: status.as_str().to_string(),
                message: "Timeout".to_string(),
            });
        }

        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}
