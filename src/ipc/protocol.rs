//! IPC 协议定义
//!
//! 定义客户端和守护进程之间的通信协议。

use serde::{Deserialize, Serialize};

/// 客户端请求
#[derive(Debug, Serialize, Deserialize)]
pub enum ClientRequest {
    /// 启动进程
    Start { name: String },

    /// 停止进程
    Stop { name: String },

    /// 重启进程
    Restart { name: String },

    /// 发送信号
    Signal { name: String, signal: String },

    /// 查询状态
    Status { name: Option<String> },

    /// 查看日志
    Logs {
        name: String,
        lines: Option<usize>,
        follow: bool,
    },

    /// 重新加载配置
    ReloadConfig,

    /// 关闭守护进程
    Shutdown,

    /// 等待进程进入 Up 状态
    WaitForUp {
        name: String,
        timeout_secs: Option<u64>,
    },

    /// 等待进程进入 Down 状态
    WaitForDown {
        name: String,
        timeout_secs: Option<u64>,
    },
}

/// 服务端响应
#[derive(Debug, Serialize, Deserialize)]
pub enum ServerResponse {
    /// 成功响应
    Ok(String),

    /// 错误响应
    Error(String),

    /// 进程状态列表
    ProcessStatus(Vec<ProcessStatus>),

    /// 日志数据
    LogData(String),

    /// 等待结果（用于 wait-for-up / wait-for-down）
    WaitResult {
        name: String,
        ok: bool,
        state: String,
        message: String,
    },
}

/// 进程状态信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessStatus {
    /// 进程名称
    pub name: String,

    /// 进程 PID
    pub pid: Option<u32>,

    /// 进程状态
    pub state: String,

    /// 运行时长（人类可读）
    pub uptime: Option<String>,

    /// 重启次数
    pub restarts: u32,

    /// 最后崩溃时间
    pub last_crash: Option<String>,
}
