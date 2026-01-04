//! 进程监督者
//!
//! 负责监控子进程并在崩溃时自动重启。
//!
//! NOTE: This module is currently not integrated into the daemon runtime.
//! It needs refactoring to work with the private field access pattern.

/*
use crate::process::instance::{ProcessInstance, ProcessState};
use crate::process::manager::ProcessManager;
use anyhow::Result;
use nix::sys::wait::{waitpid, WaitStatus};
use nix::unistd::Pid;
use std::time::Duration;
use tracing::{info, warn, error, debug};

/// 进程监督者
pub struct Supervisor {
    manager: ProcessManager,
}

impl Supervisor {
    /// 创建新的监督者
    pub fn new(manager: ProcessManager) -> Self {
        Self { manager }
    }

    /// 计算指数避让时长
    pub fn calculate_backoff(restart_count: u32, max_backoff: u64) -> Duration {
        let base: u64 = 1; // 1秒
        let seconds = (base << restart_count.min(31)).min(max_backoff);
        Duration::from_secs(seconds)
    }

    /// 启动监控循环
    pub async fn monitor_loop(&mut self) -> Result<()> {
        info!("Starting process monitor loop");

        loop {
            // 等待任意子进程退出
            match waitpid(None, None) {
                Ok(WaitStatus::Exited(pid, exit_code)) => {
                    debug!("Child process {} exited with code: {}", pid, exit_code);
                    self.handle_process_exit(pid, exit_code as i32).await;
                }
                Ok(WaitStatus::Signaled(pid, signal, _)) => {
                    debug!("Child process {} killed by signal: {:?}", pid, signal);
                    self.handle_process_signal(pid).await;
                }
                Err(nix::errno::Errno::ECHILD) => {
                    // 没有子进程，等待一段时间
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                Err(e) => {
                    error!("waitpid error: {:?}", e);
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                _ => {
                    // 其他状态，继续
                }
            }
        }
    }

    /// 处理进程退出
    async fn handle_process_exit(&mut self, pid: Pid, exit_code: i32) {
        // TODO: Refactor to use public methods only
    }

    /// 处理进程被信号杀死
    async fn handle_process_signal(&mut self, pid: Pid) {
        // TODO: Refactor to use public methods only
    }

    /// 根据 PID 查找进程名称
    fn find_process_name_by_pid(&self, pid: Pid) -> Option<String> {
        // TODO: Refactor to use public methods only
        None
    }
}
*/
