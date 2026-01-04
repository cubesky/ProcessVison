//! 进程监控器
//!
//! 负责周期性检查进程健康状态。

use crate::process::manager::ProcessManager;
use anyhow::Result;
use tracing::debug;

/// 进程监控器
pub struct ProcessMonitor {
    manager: ProcessManager,
}

impl ProcessMonitor {
    /// 创建新的进程监控器
    pub fn new(manager: ProcessManager) -> Self {
        Self { manager }
    }

    /// 启动监控循环
    pub async fn monitor_loop(&self) -> Result<()> {
        loop {
            // 检查所有进程状态
            for instance in self.manager.get_all_instances() {
                debug!(
                    "Process {} (PID: {:?}) - State: {}",
                    instance.name,
                    instance.pid,
                    instance.state.as_str()
                );
            }

            // 等待一段时间再检查
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        }
    }
}
