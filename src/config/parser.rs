//! TOML 配置文件解析器
//!
//! 负责解析进程配置文件并验证配置的有效性。

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use anyhow::{Result, Context};

/// 进程配置结构
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct ProcessConfig {
    /// 进程名称
    pub name: String,

    /// 启动命令
    pub command: String,

    /// 命令参数
    #[serde(default)]
    pub args: Vec<String>,

    /// 工作目录
    pub working_dir: Option<PathBuf>,

    /// 环境变量
    #[serde(default)]
    pub environment: Vec<String>,

    // 日志配置
    /// 日志文件路径
    pub log_path: Option<PathBuf>,

    /// 日志轮转大小限制（字节）
    #[serde(default = "default_log_rotation_size")]
    pub log_rotation_size: u64,

    /// 保留的日志文件数量
    #[serde(default = "default_log_rotation_keep")]
    pub log_rotation_keep: usize,

    // 进程控制
    /// 是否自动启动
    #[serde(default)]
    pub auto_start: bool,

    /// 是否自动重启
    #[serde(default)]
    pub auto_restart: bool,

    /// 最大重启避让时间（秒）
    #[serde(default = "default_restart_max_backoff")]
    pub restart_max_backoff: u64,

    // 生命周期钩子
    /// 前置启动命令
    pub pre_exec: Option<String>,

    /// 后置结束命令
    pub post_exec: Option<String>,

    // 进程管理
    /// PID 文件路径
    pub pid_file: Option<PathBuf>,

    /// 用户权限
    pub user: Option<String>,

    /// 组权限
    pub group: Option<String>,

    /// 进程优先级
    pub nice: Option<i32>,

    // 依赖和健康检查
    /// 依赖的其他进程列表
    #[serde(default)]
    pub depends_on: Vec<String>,

    /// 就绪检查脚本路径
    pub ready_check: Option<ReadyCheck>,
}

/// 就绪检查配置
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct ReadyCheck {
    /// 检查脚本路径
    pub command: String,

    /// 检查间隔（秒），默认5秒
    #[serde(default = "default_ready_check_interval")]
    pub interval_secs: u64,

    /// 超时时间（秒），默认60秒
    #[serde(default = "default_ready_check_timeout")]
    pub timeout_secs: u64,
}

fn default_ready_check_interval() -> u64 {
    5
}

fn default_ready_check_timeout() -> u64 {
    60
}

// 默认值函数
fn default_log_rotation_size() -> u64 {
    100 * 1024 * 1024 // 100MB
}

fn default_log_rotation_keep() -> usize {
    5
}

fn default_restart_max_backoff() -> u64 {
    10 // 10秒
}

impl ProcessConfig {
    /// 从 TOML 字符串解析配置
    pub fn from_toml(toml_str: &str) -> Result<Self> {
        let config: ProcessConfig = toml::from_str(toml_str)
            .context("Failed to parse TOML configuration")?;

        // 验证配置
        config.validate()?;

        Ok(config)
    }

    /// 从文件加载配置
    pub fn from_file(path: &PathBuf) -> Result<Self> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read config file: {:?}", path))?;

        let mut config = Self::from_toml(&content)?;

        // 如果 name 字段为空，从文件名提取
        if config.name.is_empty() {
            config.name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown")
                .to_string();
        }

        Ok(config)
    }

    /// 验证配置的有效性
    pub fn validate(&self) -> Result<()> {
        // 检查命令是否为空
        if self.command.is_empty() {
            anyhow::bail!("Command cannot be empty");
        }

        // 检查命令是否存在
        if !std::path::Path::new(&self.command).exists() {
            // 如果不是绝对路径，尝试在 PATH 中查找
            if !self.command.contains('/') {
                // 这里简化处理，实际应该在 PATH 中查找
                // 暂时只发出警告
                tracing::warn!("Command '{}' may not exist in PATH", self.command);
            }
        }

        // 检查工作目录是否存在（如果指定）
        if let Some(ref dir) = self.working_dir {
            if !dir.exists() {
                anyhow::bail!("Working directory does not exist: {:?}", dir);
            }
        }

        // 检查 nice 值范围
        if let Some(nice_val) = self.nice {
            if nice_val < -20 || nice_val > 19 {
                anyhow::bail!("Nice value must be between -20 and 19, got: {}", nice_val);
            }
        }

        // 检查 pre_exec 和 post_exec 命令
        if let Some(ref pre_exec) = self.pre_exec {
            if pre_exec.is_empty() {
                anyhow::bail!("PreExec command cannot be empty");
            }
        }

        if let Some(ref post_exec) = self.post_exec {
            if post_exec.is_empty() {
                anyhow::bail!("PostExec command cannot be empty");
            }
        }

        // Guardrail: avoid accidentally writing logs into config files.
        if let Some(ref log_path) = self.log_path {
            if log_path.extension().and_then(|s| s.to_str()) == Some("toml") {
                anyhow::bail!(
                    "log_path must not point to a .toml file (looks like a config file): {:?}",
                    log_path
                );
            }
        }

        Ok(())
    }

    /// 获取完整的命令行（包括参数）
    pub fn full_command(&self) -> Vec<String> {
        let mut cmd = vec![self.command.clone()];
        cmd.extend(self.args.clone());
        cmd
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_valid_config() {
        let toml_str = r#"
            name = "test-service"
            command = "/usr/bin/test"
            args = ["--port", "8080"]
            auto_start = true
            auto_restart = true
        "#;

        let config = ProcessConfig::from_toml(toml_str).unwrap();
        assert_eq!(config.name, "test-service");
        assert_eq!(config.command, "/usr/bin/test");
        assert_eq!(config.args, vec!["--port", "8080"]);
        assert!(config.auto_start);
        assert!(config.auto_restart);
    }

    #[test]
    fn test_reject_log_path_pointing_to_toml() {
        let toml_str = r#"
            name = "worker"
            command = "/usr/bin/bash"
            args = ["-lc", "echo hello"]
            log_path = "/etc/process-vison/process.d/worker.toml"
        "#;

        let err = ProcessConfig::from_toml(toml_str).unwrap_err();
        let msg = format!("{:#}", err);
        assert!(msg.contains("log_path must not point"));
    }

    #[test]
    fn test_default_values() {
        let toml_str = r#"
            name = "test"
            command = "/bin/test"
        "#;

        let config = ProcessConfig::from_toml(toml_str).unwrap();
        assert_eq!(config.log_rotation_size, 100 * 1024 * 1024);
        assert_eq!(config.log_rotation_keep, 5);
        assert_eq!(config.restart_max_backoff, 10);
        assert!(!config.auto_start);
        assert!(!config.auto_restart);
    }

    #[test]
    fn test_invalid_command() {
        let toml_str = r#"
            name = "test"
            command = ""
        "#;

        let result = ProcessConfig::from_toml(toml_str);
        assert!(result.is_err());
    }

    #[test]
    fn test_invalid_nice_value() {
        let toml_str = r#"
            name = "test"
            command = "/bin/test"
            nice = 100
        "#;

        let result = ProcessConfig::from_toml(toml_str);
        assert!(result.is_err());
    }
}
