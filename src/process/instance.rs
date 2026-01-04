//! 进程实例管理
//!
//! 定义进程状态和进程实例结构。

use crate::config::parser::ProcessConfig;
use chrono::{DateTime, Utc, Duration};
use serde::{Deserialize, Serialize};

#[cfg(unix)]
use nix::unistd::Pid;

#[cfg(not(unix))]
pub type Pid = u32;

/// 进程状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProcessState {
    /// 已停止 (down)
    Down,
    /// 准备中 (prepare) - 等待依赖启动
    Prepare,
    /// 运行中 (up)
    Up,
    /// 停止中 (shutting)
    Shutting,
    /// 指数避让中 (backoff) - 等待重启
    Backoff,
    /// 等待依赖 (wait-deps)
    WaitDeps,
    /// 依赖缺失 (deps-missing) - 依赖无法满足,进程已禁用
    DepsMissing,
}

impl ProcessState {
    /// 返回状态的字符串表示
    pub fn as_str(&self) -> &'static str {
        match self {
            ProcessState::Down => "down",
            ProcessState::Prepare => "prepare",
            ProcessState::Up => "up",
            ProcessState::Shutting => "shutting",
            ProcessState::Backoff => "backoff",
            ProcessState::WaitDeps => "wait-deps",
            ProcessState::DepsMissing => "deps-missing",
        }
    }

    /// 从字符串解析状态
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "down" => Some(ProcessState::Down),
            "prepare" => Some(ProcessState::Prepare),
            "up" => Some(ProcessState::Up),
            "shutting" => Some(ProcessState::Shutting),
            "backoff" => Some(ProcessState::Backoff),
            "wait-deps" => Some(ProcessState::WaitDeps),
            "deps-missing" => Some(ProcessState::DepsMissing),
            _ => None,
        }
    }

    /// 检查状态是否为活跃状态
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            ProcessState::Prepare | ProcessState::Up | ProcessState::Shutting
        )
    }

    /// 检查是否可以启动
    pub fn can_start(&self) -> bool {
        matches!(
            self,
            ProcessState::Down | ProcessState::Backoff | ProcessState::WaitDeps | ProcessState::DepsMissing
        )
    }

    /// 检查是否已就绪（可以接受依赖）
    pub fn is_ready(&self) -> bool {
        matches!(self, ProcessState::Up)
    }
}

/// 进程实例
#[derive(Debug, Clone, Serialize)]
pub struct ProcessInstance {
    /// 进程名称
    pub name: String,

    /// 进程 PID (不序列化)
    #[serde(skip)]
    pub pid: Option<Pid>,

    /// 当前状态
    pub state: ProcessState,

    /// 进程配置
    #[serde(skip)]
    pub config: ProcessConfig,

    /// 重启次数
    pub restart_count: u32,

    /// 最后启动时间
    pub last_start_time: Option<DateTime<Utc>>,

    /// 最后崩溃时间
    pub last_crash_time: Option<DateTime<Utc>>,

    /// 避让结束时间
    pub backoff_until: Option<DateTime<Utc>>,

    /// 创建时间
    pub created_at: DateTime<Utc>,
}

impl ProcessInstance {
    /// 创建新的进程实例
    pub fn new(config: ProcessConfig) -> Self {
        Self {
            name: config.name.clone(),
            pid: None,
            state: ProcessState::Down,
            config,
            restart_count: 0,
            last_start_time: None,
            last_crash_time: None,
            backoff_until: None,
            created_at: Utc::now(),
        }
    }

    /// 以 u32 形式返回 PID（用于序列化/展示）
    pub fn pid_u32(&self) -> Option<u32> {
        #[cfg(unix)]
        {
            self.pid.map(|p| p.as_raw() as u32)
        }

        #[cfg(not(unix))]
        {
            self.pid
        }
    }

    /// 计算运行时长
    pub fn uptime(&self) -> Option<Duration> {
        self.last_start_time.map(|start| Utc::now().signed_duration_since(start))
    }

    /// 格式化运行时长
    pub fn formatted_uptime(&self) -> Option<String> {
        self.uptime().map(|duration| {
            let total_seconds = duration.num_seconds().abs();

            if total_seconds < 60 {
                format!("{}s", total_seconds)
            } else if total_seconds < 3600 {
                let minutes = total_seconds / 60;
                let seconds = total_seconds % 60;
                format!("{}m {}s", minutes, seconds)
            } else {
                let hours = total_seconds / 3600;
                let minutes = (total_seconds % 3600) / 60;
                format!("{}h {}m", hours, minutes)
            }
        })
    }

    /// 检查是否处于避让期
    pub fn is_in_backoff(&self) -> bool {
        if let Some(backoff_until) = self.backoff_until {
            Utc::now() < backoff_until
        } else {
            false
        }
    }

    /// 获取剩余避让时间
    pub fn backoff_remaining(&self) -> Option<Duration> {
        self.backoff_until.map(|until| {
            let duration = until.signed_duration_since(Utc::now());
            if duration.num_seconds() < 0 {
                Duration::zero()
            } else {
                duration
            }
        })
    }

    /// 设置状态为准备中
    pub fn set_prepare(&mut self) {
        self.state = ProcessState::Prepare;
    }

    /// 设置状态为运行中 (up)
    pub fn set_up(&mut self, pid: Pid) {
        self.pid = Some(pid);
        self.state = ProcessState::Up;
        self.last_start_time = Some(Utc::now());
        self.backoff_until = None;
        self.restart_count = 0; // 成功启动后重置计数
    }

    #[cfg(unix)]
    pub fn set_up_u32(&mut self, pid: u32) {
        self.set_up(Pid::from_raw(pid as i32));
    }

    #[cfg(not(unix))]
    pub fn set_up_u32(&mut self, pid: u32) {
        self.set_up(pid);
    }

    /// 设置状态为停止中
    pub fn set_shutting(&mut self) {
        self.state = ProcessState::Shutting;
    }

    /// 设置状态为已停止 (down)
    pub fn set_down(&mut self) {
        self.state = ProcessState::Down;
        self.pid = None;
    }

    /// 设置状态为避让中
    pub fn set_backoff(&mut self, backoff_duration: std::time::Duration) {
        self.state = ProcessState::Backoff;
        self.backoff_until = Some(Utc::now() + chrono::Duration::from_std(backoff_duration).unwrap());
        self.restart_count += 1;
        self.pid = None;
    }

    /// 设置状态为等待依赖
    pub fn set_wait_deps(&mut self) {
        self.state = ProcessState::WaitDeps;
    }

    /// 设置状态为运行中 (alias for set_up)
    pub fn set_running(&mut self, pid: Pid) {
        self.set_up(pid);
    }

    /// 设置状态为已停止 (alias for set_down)
    pub fn set_stopped(&mut self) {
        self.set_down();
    }

    /// 设置状态为依赖缺失
    pub fn set_deps_missing(&mut self) {
        self.state = ProcessState::DepsMissing;
        self.pid = None; // 确保进程已停止
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_config() -> ProcessConfig {
        ProcessConfig {
            name: "test".to_string(),
            command: "/bin/test".to_string(),
            args: vec![],
            working_dir: None,
            environment: vec![],
            log_path: None,
            log_rotation_size: 100 * 1024 * 1024,
            log_rotation_keep: 5,
            auto_start: false,
            auto_restart: false,
            restart_max_backoff: 10,
            pre_exec: None,
            post_exec: None,
            pid_file: None,
            user: None,
            group: None,
            nice: None,
            depends_on: vec![],
            ready_check: None,
        }
    }

    #[test]
    fn test_process_state_conversions() {
        assert_eq!(ProcessState::Up.as_str(), "up");
        assert_eq!(ProcessState::from_str("up"), Some(ProcessState::Up));
        assert_eq!(ProcessState::from_str("invalid"), None);
    }

    #[test]
    fn test_process_state_active() {
        assert!(ProcessState::Up.is_active());
        assert!(ProcessState::Prepare.is_active());
        assert!(!ProcessState::Down.is_active());
    }

    #[test]
    fn test_process_instance_creation() {
        let config = create_test_config();
        let instance = ProcessInstance::new(config);

        assert_eq!(instance.name, "test");
        assert_eq!(instance.state, ProcessState::Down);
        assert_eq!(instance.pid, None);
        assert_eq!(instance.restart_count, 0);
    }

    #[test]
    fn test_set_up() {
        let config = create_test_config();
        let mut instance = ProcessInstance::new(config);

        instance.set_up_u32(1234);

        assert_eq!(instance.state, ProcessState::Up);
        assert!(instance.pid.is_some());
        assert!(instance.last_start_time.is_some());
    }

    #[test]
    fn test_backoff_remaining() {
        let config = create_test_config();
        let mut instance = ProcessInstance::new(config);

        // 设置 5 秒避让
        instance.set_backoff(std::time::Duration::from_secs(5));

        assert_eq!(instance.state, ProcessState::Backoff);
        assert_eq!(instance.restart_count, 1);
        assert!(instance.backoff_until.is_some());
        assert!(instance.is_in_backoff());
    }
}
