//! IPC 客户端
//!
//! 负责向守护进程发送请求。

use crate::ipc::protocol::{ClientRequest, ServerResponse};
use anyhow::Result;
use std::path::PathBuf;
use tokio::net::UnixStream;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// IPC 客户端
pub struct IpcClient {
    socket_path: PathBuf,
}

impl IpcClient {
    /// 创建新的 IPC 客户端
    pub fn new(socket_path: PathBuf) -> Self {
        Self { socket_path }
    }

    /// 发送请求并接收响应
    pub async fn send_request(&self, request: ClientRequest) -> Result<ServerResponse> {
        // 连接到 Unix Socket
        let mut stream = UnixStream::connect(&self.socket_path).await?;

        // 序列化请求
        let request_bytes = serde_json::to_vec(&request)?;

        // 发送请求长度
        stream.write_all(&(request_bytes.len() as u64).to_be_bytes()).await?;

        // 发送请求体
        stream.write_all(&request_bytes).await?;

        // 读取响应长度
        let mut len_buf = [0u8; 8];
        stream.read_exact(&mut len_buf).await?;
        let len = u64::from_be_bytes(len_buf) as usize;

        // 读取响应体
        let mut resp_buf = vec![0u8; len];
        stream.read_exact(&mut resp_buf).await?;

        // 反序列化响应
        let response: ServerResponse = serde_json::from_slice(&resp_buf)?;

        Ok(response)
    }
}
