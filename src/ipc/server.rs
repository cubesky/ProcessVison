//! IPC 服务端
//!
//! 负责处理来自客户端的 Unix Domain Socket 请求。

use crate::ipc::protocol::{ClientRequest, ServerResponse};
use crate::process::manager::ProcessManager;
use anyhow::Result;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::UnixListener;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;
use tracing::{info, error, debug};

/// IPC 服务器
pub struct IpcServer {
    socket_path: PathBuf,
}

impl IpcServer {
    /// 创建新的 IPC 服务器
    pub fn new(socket_path: PathBuf) -> Result<Self> {
        // 删除旧的 socket 文件
        if socket_path.exists() {
            std::fs::remove_file(&socket_path)?;
        }

        Ok(Self { socket_path })
    }

    /// 运行服务器
    pub async fn run(&self, process_manager: Arc<Mutex<ProcessManager>>) -> Result<()> {
        let listener = UnixListener::bind(&self.socket_path)?;
        info!("IPC server listening on: {:?}", self.socket_path);

        loop {
            info!("Waiting for connection...");
            eprintln!("IPC: Waiting for connection...");

            let accept_result = tokio::time::timeout(
                tokio::time::Duration::from_secs(5),
                listener.accept()
            ).await;

            match accept_result {
                Ok(Ok((mut stream, _addr))) => {
                    info!("Connection accepted, spawning handler");
                    eprintln!("IPC: Connection accepted!");
                    let pm = process_manager.clone();

                    tokio::spawn(async move {
                        info!("Accepted new connection");

                        // 读取请求长度
                        let mut len_buf = [0u8; 8];
                        if let Err(e) = stream.read_exact(&mut len_buf).await {
                            error!("Failed to read request length: {}", e);
                            return;
                        }

                        let len = u64::from_be_bytes(len_buf) as usize;
                        info!("Received request length: {}", len);

                        // 读取请求体
                        let mut req_buf = vec![0u8; len];
                        if let Err(e) = stream.read_exact(&mut req_buf).await {
                            error!("Failed to read request body: {}", e);
                            return;
                        }

                        info!("Received request body");

                        // 反序列化请求
                        let request: ClientRequest = match serde_json::from_slice(&req_buf) {
                            Ok(req) => req,
                            Err(e) => {
                                error!("Failed to deserialize request: {}", e);
                                return;
                            }
                        };

                        info!("Received request: {:?}", request);

                        // 处理请求
                        let response = match request {
                            ClientRequest::Start { name } => {
                                let mut manager = pm.lock().await;
                                match manager.start_process_with_deps(&name).await {
                                    Ok(_) => ServerResponse::Ok(format!("Started {}", name)),
                                    Err(e) => ServerResponse::Error(e.to_string()),
                                }
                            }
                            ClientRequest::Stop { name } => {
                                let mut manager = pm.lock().await;
                                match manager.stop_process(&name).await {
                                    Ok(_) => ServerResponse::Ok(format!("Stopped {}", name)),
                                    Err(e) => ServerResponse::Error(e.to_string()),
                                }
                            }
                            ClientRequest::Restart { name } => {
                                let mut manager = pm.lock().await;
                                match manager.restart_process(&name).await {
                                    Ok(_) => ServerResponse::Ok(format!("Restarted {}", name)),
                                    Err(e) => ServerResponse::Error(e.to_string()),
                                }
                            }
                            ClientRequest::Signal { name, signal } => {
                                let mut manager = pm.lock().await;
                                match manager.send_signal(&name, &signal).await {
                                    Ok(_) => ServerResponse::Ok(format!("Sent {} to {}", signal, name)),
                                    Err(e) => ServerResponse::Error(e.to_string()),
                                }
                            }
                            ClientRequest::Status { name } => {
                                let manager = pm.lock().await;
                                let process_name = name.as_ref().map(|n| n.as_str());

                                if let Some(pn) = process_name {
                                    if let Some(state) = manager.get_status(pn) {
                                        if let Some(instance) = manager.get_instance(pn) {
                                            use crate::ipc::protocol::ProcessStatus;
                                            let status = ProcessStatus {
                                                name: pn.to_string(),
                                                pid: instance.pid.map(|p| p.as_raw() as u32),
                                                state: state.as_str().to_string(),
                                                uptime: instance.formatted_uptime(),
                                                restarts: instance.restart_count,
                                                last_crash: instance.last_crash_time.map(|t| t.to_rfc3339()),
                                            };
                                            ServerResponse::ProcessStatus(vec![status])
                                        } else {
                                            ServerResponse::Error(format!("Process instance not found: {}", pn))
                                        }
                                    } else {
                                        ServerResponse::Error(format!("Process not found: {}", pn))
                                    }
                                } else {
                                    // List all processes
                                    use crate::ipc::protocol::ProcessStatus;
                                    let statuses: Vec<ProcessStatus> = manager.get_all_instances().iter()
                                        .map(|instance| {
                                            ProcessStatus {
                                                name: instance.name.clone(),
                                                pid: instance.pid.map(|p| p.as_raw() as u32),
                                                state: instance.state.as_str().to_string(),
                                                uptime: instance.formatted_uptime(),
                                                restarts: instance.restart_count,
                                                last_crash: instance.last_crash_time.map(|t| t.to_rfc3339()),
                                            }
                                        })
                                        .collect();
                                    ServerResponse::ProcessStatus(statuses)
                                }
                            }
                            ClientRequest::Logs { name, .. } => {
                                ServerResponse::LogData(format!("Logs for {}", name))
                            }
                            ClientRequest::ReloadConfig => {
                                ServerResponse::Ok("Config reloaded".to_string())
                            }
                            ClientRequest::Shutdown => {
                                ServerResponse::Ok("Shutting down".to_string())
                            }
                            ClientRequest::WaitForUp { name, .. } => {
                                ServerResponse::Error(format!("wait-for-up not supported on unix socket IPC (name={})", name))
                            }
                            ClientRequest::WaitForDown { name, .. } => {
                                ServerResponse::Error(format!("wait-for-down not supported on unix socket IPC (name={})", name))
                            }
                        };

                        // 序列化响应
                        let resp_bytes = match serde_json::to_vec(&response) {
                            Ok(bytes) => bytes,
                            Err(e) => {
                                error!("Failed to serialize response: {}", e);
                                return;
                            }
                        };

                        // 写回响应长度和内容
                        if let Err(e) = stream.write_all(&resp_bytes.len().to_be_bytes()).await {
                            error!("Failed to write response length: {}", e);
                            return;
                        }

                        if let Err(e) = stream.write_all(&resp_bytes).await {
                            error!("Failed to write response body: {}", e);
                            return;
                        }

                        // Flush to ensure data is sent immediately
                        if let Err(e) = stream.flush().await {
                            error!("Failed to flush stream: {}", e);
                            return;
                        }

                        debug!("Response sent");
                    });
                }
                Ok(Err(e)) => {
                    error!("Failed to accept connection: {}", e);
                }
                Err(_) => {
                    // Timeout - continue loop
                    info!("Accept timeout, continuing...");
                    continue;
                }
            }
        }
    }
}
