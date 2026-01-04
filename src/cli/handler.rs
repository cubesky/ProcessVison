//! CLI 命令处理器
//!
//! 负责处理各个 CLI 命令。

use crate::cli::commands::Commands;
use crate::ipc::protocol::{ClientRequest, ServerResponse};
use anyhow::Result;
use std::path::PathBuf;
use std::time::Duration;

/// CLI 命令处理器
pub struct CliHandler {
    server_url: String,
}

impl CliHandler {
    /// 创建新的 CLI 处理器
    pub fn new() -> Self {
        let server_url = "http://127.0.0.1:3000".to_string();
        Self { server_url }
    }

    /// 处理命令
    pub async fn handle(&self, command: Commands) -> Result<()> {
        match command {
            Commands::Daemon { foreground } => {
                self.handle_daemon(foreground).await?;
            }
            Commands::Start { name } => {
                self.send_request(ClientRequest::Start { name }).await?;
            }
            Commands::Stop { name } => {
                self.send_request(ClientRequest::Stop { name }).await?;
            }
            Commands::Restart { name } => {
                self.send_request(ClientRequest::Restart { name }).await?;
            }
            Commands::Signal { name, signal } => {
                self.send_request(ClientRequest::Signal { name, signal }).await?;
            }
            Commands::Status { name } => {
                let response = self.send_request(ClientRequest::Status { name }).await?;
                self.display_status(response);
            }
            Commands::Logs { name, lines, follow } => {
                if follow {
                    self.stream_logs_ws(&name, lines).await?;
                } else {
                    let response = self
                        .send_request(ClientRequest::Logs {
                            name,
                            lines: Some(lines),
                            follow,
                        })
                        .await?;
                    self.display_logs(response);
                }
            }
            Commands::List => {
                let response = self.send_request(ClientRequest::Status { name: None }).await?;
                self.display_status(response);
            }
            Commands::Reload => {
                self.send_request(ClientRequest::ReloadConfig).await?;
            }
            Commands::Shutdown => {
                self.send_request(ClientRequest::Shutdown).await?;
            }
            Commands::WaitForUp { name, timeout_secs } => {
                let response = self
                    .send_request(ClientRequest::WaitForUp {
                        name: name.clone(),
                        timeout_secs: Some(timeout_secs),
                    })
                    .await?;
                self.exit_from_wait_response(response);
            }
            Commands::WaitForDown { name, timeout_secs } => {
                let response = self
                    .send_request(ClientRequest::WaitForDown {
                        name: name.clone(),
                        timeout_secs: Some(timeout_secs),
                    })
                    .await?;
                self.exit_from_wait_response(response);
            }
        }

        Ok(())
    }

    async fn stream_logs_ws(&self, name: &str, lines: usize) -> Result<()> {
        use futures_util::StreamExt;
        use tokio_tungstenite::connect_async;
        use tokio_tungstenite::tungstenite::Message;

        let ws_url = {
            let base = self.server_url.trim_end_matches('/');
            let base = if let Some(rest) = base.strip_prefix("http://") {
                format!("ws://{}", rest)
            } else if let Some(rest) = base.strip_prefix("https://") {
                format!("wss://{}", rest)
            } else {
                base.to_string()
            };

            format!("{}/ws/logs/{}?lines={}&follow=true", base, name, lines)
        };

        let (stream, _) = connect_async(ws_url).await?;
        let (_write, mut read) = stream.split();

        while let Some(msg) = read.next().await {
            match msg? {
                Message::Text(text) => {
                    print!("{}", text);
                }
                Message::Binary(bytes) => {
                    print!("{}", String::from_utf8_lossy(&bytes));
                }
                Message::Close(_) => break,
                _ => {}
            }
        }

        Ok(())
    }

    /// 处理 daemon 命令
    async fn handle_daemon(&self, foreground: bool) -> Result<()> {
        if !foreground {
            use daemonize::Daemonize;

            // 配置日志文件路径
            let log_file = PathBuf::from("/var/log/process-vison/daemon.log");
            let pid_file = PathBuf::from("/var/run/process-vison/daemon.pid");

            // 确保日志目录存在
            if let Some(parent) = log_file.parent() {
                std::fs::create_dir_all(parent)?;
            }

            // 打开日志文件用于 stdout/stderr 重定向
            let stdout_file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_file)?;

            // 守护进程化 - 将 stdout/stderr 重定向到日志文件
            // 使用 clone，因为 daemonize 会获取所有权
            Daemonize::new()
                .pid_file(pid_file)
                .stdout(stdout_file.try_clone()?)
                .stderr(stdout_file.try_clone()?)
                .start()
                .expect("Failed to daemonize");

            // 重新初始化日志系统（daemonize 后需要）
            // 使用 try_init() 因为 main.rs 中已经设置过全局默认
            let _ = tracing_subscriber::fmt()
                .with_env_filter(
                    tracing_subscriber::EnvFilter::from_default_env()
                        .add_directive(tracing::Level::INFO.into())
                        .add_directive("hyper_util=error".parse()?)
                        .add_directive("hyper=error".parse()?)
                        .add_directive("reqwest=error".parse()?)
                )
                .with_writer(std::sync::Arc::new(stdout_file))
                .try_init();
        }

        tracing::info!("=== Process-Vison daemon started{} ===", if foreground { " (foreground)" } else { "" });

        // 启动守护进程运行时
        let config_dir = PathBuf::from("/etc/process-vison/process.d");
        let pid_dir = PathBuf::from("/var/run/process-vison");
        let bind_addr = "127.0.0.1:3000".to_string();

        let mut runtime = crate::daemon::runtime::DaemonRuntime::new(
            config_dir,
            pid_dir,
            bind_addr,
        )?;

        if let Err(e) = runtime.start().await {
            tracing::error!("Daemon runtime failed: {}", e);
            return Err(e);
        }

        Ok(())
    }

    /// 发送请求到守护进程
    async fn send_request(&self, request: ClientRequest) -> Result<ServerResponse> {
        use reqwest::Client;

        // 避免 daemon 未启动时 CLI 卡住：为连接和请求都设置超时
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(5))
            .build()?;
        let base_url = &self.server_url;

        let connect_hint = format!(
            "Failed to reach daemon at {} (start it with `process-vison daemon -f` in another terminal)",
            base_url
        );

        // 根据请求类型构造 HTTP 请求
        let response = match request {
            ClientRequest::Start { name } => {
                client.post(format!("{}/start/{}", base_url, name))
                    .send().await
                    .map_err(|e| anyhow::anyhow!("{}: {}", connect_hint, e))?
                    .json::<ServerResponse>()
                    .await?
            }
            ClientRequest::Stop { name } => {
                client.post(format!("{}/stop/{}", base_url, name))
                    .send().await
                    .map_err(|e| anyhow::anyhow!("{}: {}", connect_hint, e))?
                    .json::<ServerResponse>()
                    .await?
            }
            ClientRequest::Restart { name } => {
                client.post(format!("{}/restart/{}", base_url, name))
                    .send().await
                    .map_err(|e| anyhow::anyhow!("{}: {}", connect_hint, e))?
                    .json::<ServerResponse>()
                    .await?
            }
            ClientRequest::Signal { name, signal } => {
                client.post(format!("{}/signal/{}/{}", base_url, name, signal))
                    .send().await
                    .map_err(|e| anyhow::anyhow!("{}: {}", connect_hint, e))?
                    .json::<ServerResponse>()
                    .await?
            }
            ClientRequest::Status { name } => {
                if let Some(name) = name {
                    client.get(format!("{}/status/{}", base_url, name))
                        .send().await
                        .map_err(|e| anyhow::anyhow!("{}: {}", connect_hint, e))?
                        .json::<ServerResponse>()
                        .await?
                } else {
                    client.get(format!("{}/status", base_url))
                        .send().await
                        .map_err(|e| anyhow::anyhow!("{}: {}", connect_hint, e))?
                        .json::<ServerResponse>()
                        .await?
                }
            }
            ClientRequest::Logs { name, lines, follow } => {
                let mut req = client.get(format!("{}/logs/{}", base_url, name));

                // 兼容旧行为：使用 query 参数传递，便于后续实现 tail/follow。
                if let Some(lines) = lines {
                    req = req.query(&[("lines", lines)]);
                }
                req = req.query(&[("follow", follow)]);

                let resp = req
                    .send().await
                    .map_err(|e| anyhow::anyhow!("{}: {}", connect_hint, e))?;

                // 如果不是 2xx（例如 404 返回 HTML），不要直接 JSON decode
                let resp = resp.error_for_status().map_err(|e| anyhow::anyhow!(
                    "HTTP error from daemon at {}: {}",
                    base_url,
                    e
                ))?;

                resp.json::<ServerResponse>().await?
            }
            ClientRequest::ReloadConfig => {
                client.post(format!("{}/reload", base_url))
                    .send().await
                    .map_err(|e| anyhow::anyhow!("{}: {}", connect_hint, e))?
                    .json::<ServerResponse>()
                    .await?
            }
            ClientRequest::Shutdown => {
                client.post(format!("{}/shutdown", base_url))
                    .send().await
                    .map_err(|e| anyhow::anyhow!("{}: {}", connect_hint, e))?
                    .json::<ServerResponse>()
                    .await?
            }
            ClientRequest::WaitForUp { name, timeout_secs } => {
                let mut req = client.get(format!("{}/wait-for-up/{}", base_url, name));
                if let Some(timeout_secs) = timeout_secs {
                    req = req.query(&[("timeout_secs", timeout_secs)]);
                }
                req.send().await
                    .map_err(|e| anyhow::anyhow!("{}: {}", connect_hint, e))?
                    .json::<ServerResponse>()
                    .await?
            }
            ClientRequest::WaitForDown { name, timeout_secs } => {
                let mut req = client.get(format!("{}/wait-for-down/{}", base_url, name));
                if let Some(timeout_secs) = timeout_secs {
                    req = req.query(&[("timeout_secs", timeout_secs)]);
                }
                req.send().await
                    .map_err(|e| anyhow::anyhow!("{}: {}", connect_hint, e))?
                    .json::<ServerResponse>()
                    .await?
            }
        };

        match &response {
            ServerResponse::Ok(msg) => {
                println!("{}", msg);
            }
            ServerResponse::Error(err) => {
                eprintln!("Error: {}", err);
            }
            _ => {}
        }

        Ok(response)
    }

    fn exit_from_wait_response(&self, response: ServerResponse) -> ! {
        // exit code 0: ok
        // exit code 2: timeout
        // exit code 3: deps-missing
        // exit code 1: other error
        match response {
            ServerResponse::WaitResult { ok, state, message, .. } => {
                if ok {
                    std::process::exit(0);
                }
                if state == "deps-missing" {
                    eprintln!("Error: {}", message);
                    std::process::exit(3);
                }
                if message == "Timeout" {
                    eprintln!("Error: timeout");
                    std::process::exit(2);
                }
                eprintln!("Error: {}", message);
                std::process::exit(1);
            }
            ServerResponse::Error(err) => {
                eprintln!("Error: {}", err);
                std::process::exit(1);
            }
            other => {
                eprintln!("Error: unexpected response: {:?}", other);
                std::process::exit(1);
            }
        }
    }

    /// 显示进程状态
    fn display_status(&self, response: ServerResponse) {
        if let ServerResponse::ProcessStatus(processes) = response {
            if processes.is_empty() {
                println!("No processes found");
                return;
            }

            println!("{:<20} {:<10} {:<10} {:<15} {:<10}", "Name", "PID", "State", "Uptime", "Restarts");
            println!("{}", "-".repeat(65));

            for p in processes {
                println!(
                    "{:<20} {:<10} {:<10} {:<15} {:<10}",
                    p.name,
                    p.pid.map(|p| p.to_string()).unwrap_or_else(|| "N/A".to_string()),
                    p.state,
                    p.uptime.unwrap_or_else(|| "N/A".to_string()),
                    p.restarts
                );
            }
        }
    }

    /// 显示日志
    fn display_logs(&self, response: ServerResponse) {
        if let ServerResponse::LogData(logs) = response {
            println!("{}", logs);
        }
    }
}
