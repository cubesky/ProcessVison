//! ReadyCheck 执行器
//!
//! 负责执行就绪检查脚本。

use crate::config::parser::ReadyCheck;
use anyhow::{Result, Context};
use tokio::process::Command;
use tokio::time::{sleep, Duration, timeout};
use tracing::{debug, info, warn};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone)]
struct CheckAttempt {
    ok: bool,
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// ReadyCheck 执行器
pub struct ReadyCheckExecutor;

impl ReadyCheckExecutor {
    /// 执行就绪检查，直到成功或超时
    pub async fn wait_until_ready(
        check: &ReadyCheck,
        process_name: &str,
    ) -> Result<()> {
        Self::wait_until_ready_with_check(check, process_name, None).await
    }

    /// 执行就绪检查，直到成功或超时（带并发控制）
    pub async fn wait_until_ready_with_check(
        check: &ReadyCheck,
        process_name: &str,
        running_flag: Option<Arc<AtomicBool>>,
    ) -> Result<()> {
        info!(
            "Starting ready check for {} (interval: {}s, timeout: {}s)",
            process_name, check.interval_secs, check.timeout_secs
        );

        let mut last_detail: Option<String> = None;

        let start_time = std::time::Instant::now();
        let timeout_duration = Duration::from_secs(check.timeout_secs);
        let interval = Duration::from_secs(check.interval_secs);

        loop {
            // 如果有运行标志,检查上一次检查是否还在运行
            if let Some(flag) = &running_flag {
                if flag.load(Ordering::Relaxed) {
                    debug!("Previous ready check still running for {}, skipping this iteration", process_name);
                    // 等待下一次检查间隔
                    sleep(interval).await;
                    continue;
                }
            }

            // 检查是否超时
            let elapsed = start_time.elapsed();
            let timeout_secs = timeout_duration.as_secs();
            if elapsed.as_secs() >= timeout_secs {
                if let Some(detail) = &last_detail {
                    warn!(
                        "Ready check timeout for {} after {}s (last: {})",
                        process_name,
                        check.timeout_secs,
                        detail
                    );
                    anyhow::bail!("Ready check timeout for {} (last: {})", process_name, detail);
                } else {
                    warn!(
                        "Ready check timeout for {} after {}s",
                        process_name,
                        check.timeout_secs
                    );
                    anyhow::bail!("Ready check timeout for {}", process_name);
                }
            }

            // 设置运行标志（如果提供了）
            if let Some(flag) = &running_flag {
                flag.store(true, Ordering::Relaxed);
            }

            // 执行检查
            let check_result = Self::execute_check(&check.command, process_name).await;

            // 清除运行标志
            if let Some(flag) = &running_flag {
                flag.store(false, Ordering::Relaxed);
            }

            match check_result {
                Ok(attempt) if attempt.ok => {
                    info!("Ready check passed for {}", process_name);
                    return Ok(());
                }
                Ok(attempt) => {
                    let detail = format!(
                        "command='{}' exit={:?} stdout='{}' stderr='{}'",
                        check.command,
                        attempt.exit_code,
                        attempt.stdout.trim(),
                        attempt.stderr.trim()
                    );
                    last_detail = Some(detail);
                    debug!("Ready check failed for {}, will retry", process_name);
                }
                Err(e) => {
                    last_detail = Some(format!("command='{}' error='{}'", check.command, e));
                    warn!("Ready check error for {}: {}", process_name, e);
                }
            }

            // 等待下一次检查
            sleep(interval).await;
        }
    }

    /// 执行单次检查
    async fn execute_check(command: &str, process_name: &str) -> Result<CheckAttempt> {
        debug!("Executing ready check for {}: {}", process_name, command);

        // IMPORTANT: do not split by whitespace.
        // Ready-check commands often include quoting, pipes, and shell syntax.
        // We execute them via `sh -lc <command>` so the string is interpreted correctly.
        let result = timeout(
            Duration::from_secs(5),
            Command::new("sh").arg("-lc").arg(command).output(),
        )
        .await;

        match result {
            Ok(Ok(output)) => {
                let success = output.status.success();
                Ok(CheckAttempt {
                    ok: success,
                    exit_code: output.status.code(),
                    stdout: String::from_utf8_lossy(&output.stdout).to_string(),
                    stderr: String::from_utf8_lossy(&output.stderr).to_string(),
                })
            }
            Ok(Err(e)) => {
                Err(e).with_context(|| format!("Ready check command failed: {}", command))
            }
            Err(_) => {
                Ok(CheckAttempt {
                    ok: false,
                    exit_code: None,
                    stdout: String::new(),
                    stderr: "timed out".to_string(),
                })
            }
        }
    }
}
