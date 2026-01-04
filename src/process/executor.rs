//! 钩子执行器
//!
//! 负责执行 PreExec 和 PostExec 钩子命令。

use anyhow::{Result, Context};
use tokio::process::Command;
use tracing::{debug, error};

/// 钩子执行器
pub struct Executor;

impl Executor {
    /// 创建新的执行器
    pub fn new() -> Self {
        Self
    }

    /// 执行钩子命令
    pub async fn execute_hook(&self, command: &str) -> Result<()> {
        debug!("Executing hook command: {}", command);

        // IMPORTANT: do not split by whitespace.
        // Hooks often include quoting, pipes, redirects, etc.
        let output = Command::new("sh")
            .arg("-lc")
            .arg(command)
            .output()
            .await
            .with_context(|| format!("Failed to execute hook: {}", command))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            error!("Hook command failed: {} - {}", command, stderr);
            anyhow::bail!("Hook command failed with exit code: {:?}", output.status.code());
        }

        debug!("Hook command completed successfully: {}", command);
        Ok(())
    }
}
