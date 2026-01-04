//! Process-Vison - Linux 进程长时间运行管理工具
//!
//! 这是一个基于 Rust 开发的进程管理守护进程，支持通过 TOML 配置文件管理多个进程，
//! 提供完整的进程生命周期管理、日志管理、崩溃恢复等功能。
//!
//! **注意**: 此工具仅支持 Linux/Unix 系统。

pub mod config;
pub mod process;
pub mod ipc;
pub mod logging;
pub mod cli;

#[cfg(unix)]
pub mod daemon;

pub use config::{parser::ProcessConfig, loader::ConfigLoader};
pub use process::{instance::ProcessState};
pub use ipc::{protocol::{ClientRequest, ServerResponse, ProcessStatus}};
pub use cli::commands::Cli;

// Unix-specific exports
#[cfg(unix)]
pub use process::{instance::ProcessInstance, manager::ProcessManager};
#[cfg(unix)]
pub use ipc::client::IpcClient;
