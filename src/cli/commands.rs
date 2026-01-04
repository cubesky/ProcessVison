//! CLI 命令定义
//!
//! 使用 clap 定义所有命令行命令。

use clap::{Parser, Subcommand};

/// Process-Vison - Linux 进程长时间运行管理工具
#[derive(Parser)]
#[command(name = "process-vison")]
#[command(author = "Process-Vison Contributors")]
#[command(version = "0.1.0")]
#[command(about = "A Linux process manager daemon", long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

/// CLI 子命令
#[derive(Subcommand)]
pub enum Commands {
    /// 启动守护进程
    Daemon {
        /// 前台运行（不进行 daemonize），便于在终端/WSL 调试
        #[arg(short = 'f', long)]
        foreground: bool,
    },

    /// 启动指定进程
    Start {
        /// 进程名称
        name: String,
    },

    /// 停止指定进程
    Stop {
        /// 进程名称
        name: String,
    },

    /// 重启指定进程
    Restart {
        /// 进程名称
        name: String,
    },

    /// 向进程发送信号
    Signal {
        /// 进程名称
        name: String,

        /// 信号名称或编号（如: SIGTERM, SIGHUP, 9, 15 等）
        signal: String,
    },

    /// 查看进程状态
    Status {
        /// 进程名称（可选，不指定则列出所有）
        name: Option<String>,
    },

    /// 查看进程日志
    Logs {
        /// 进程名称
        name: String,

        /// 显示的行数
        #[arg(short, long, default_value_t = 100)]
        lines: usize,

        /// 持续跟踪日志（类似tail -f）
        #[arg(short, long)]
        follow: bool,
    },

    /// 列出所有管理的服务
    List,

    /// 重新加载配置文件
    Reload,

    /// 关闭守护进程
    Shutdown,

    /// 等待进程进入 up 状态（通过退出码返回结果）
    WaitForUp {
        /// 进程名称
        name: String,

        /// 超时时间（秒）
        #[arg(long, default_value_t = 30)]
        timeout_secs: u64,
    },

    /// 等待进程进入 down 状态（通过退出码返回结果）
    WaitForDown {
        /// 进程名称
        name: String,

        /// 超时时间（秒）
        #[arg(long, default_value_t = 30)]
        timeout_secs: u64,
    },
}
