//! 进程管理器
//!
//! 负责进程的启动、停止和状态管理。

use crate::config::parser::ProcessConfig;
use crate::logging::rotation::LogRotator;
use crate::process::instance::{ProcessInstance, ProcessState};
use crate::process::executor::Executor;
use crate::process::readycheck::ReadyCheckExecutor;
use crate::config::deps::DependencyResolver;
use anyhow::{Result, Context, bail};
use nix::unistd::Pid;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::io::Write;
use tracing::{info, error, warn, debug};
use tokio::process::Command as TokioCommand;
use tokio::io::AsyncReadExt;
use tokio::time::{Duration, Instant};

/// 进程管理器
pub struct ProcessManager {
    /// 进程实例映射
    instances: HashMap<String, ProcessInstance>,
    /// PID 目录
    pid_dir: PathBuf,
    /// 钩子执行器
    executor: Executor,
}

impl ProcessManager {
    /// 创建新的进程管理器
    pub fn new(pid_dir: PathBuf) -> Result<Self> {
        // 确保 PID 目录存在
        std::fs::create_dir_all(&pid_dir)
            .with_context(|| format!("Failed to create PID directory: {:?}", pid_dir))?;

        Ok(Self {
            instances: HashMap::new(),
            pid_dir,
            executor: Executor::new(),
        })
    }

    /// 添加进程配置
    pub fn add_process(&mut self, config: ProcessConfig) {
        let name = config.name.clone();
        let instance = ProcessInstance::new(config);
        self.instances.insert(name, instance);
    }

    /// 根据当前配置刷新 deps-missing 状态：缺失依赖的进程（非运行态）标记为 deps-missing。
    pub fn refresh_deps_missing(&mut self) {
        let existing: std::collections::HashSet<String> = self.instances.keys().cloned().collect();
        for instance in self.instances.values_mut() {
            let has_missing = instance
                .config
                .depends_on
                .iter()
                .any(|dep| !existing.contains(dep));

            if has_missing {
                if !instance.state.is_active() {
                    instance.set_deps_missing();
                }
            } else if instance.state == ProcessState::DepsMissing {
                // 依赖已满足：回退到 down，让用户决定是否 start
                instance.set_down();
            }
        }
    }

    /// 启动进程
    pub async fn start_process(&mut self, name: &str) -> Result<()> {
        let instance = self.instances.get_mut(name)
            .ok_or_else(|| anyhow::anyhow!("Process not found: {}", name))?;

        // 检查状态
        if !instance.state.can_start() {
            bail!("Process {} is in {} state and cannot be started", name, instance.state.as_str());
        }

        info!("Starting process: {}", name);
        instance.state = ProcessState::Prepare;

        // 执行 PreExec 钩子
        if let Some(ref pre_exec) = instance.config.pre_exec {
            debug!("Executing PreExec hook for {}", name);
            self.executor.execute_hook(pre_exec).await
                .with_context(|| format!("PreExec hook failed for {}", name))?;
        }

        // 构建命令
        let cmd = &instance.config.command;
        let args = &instance.config.args;
        let log_path = instance.config.log_path.clone();
        let log_rotation_size = instance.config.log_rotation_size;
        let log_rotation_keep = instance.config.log_rotation_keep;

        debug!("Executing: {} {:?}", cmd, args);

        // 启动进程
        let mut child = TokioCommand::new(cmd);
        child.args(args);

        // 设置工作目录
        if let Some(ref working_dir) = instance.config.working_dir {
            child.current_dir(working_dir);
        }

        // 设置环境变量
        for env in &instance.config.environment {
            let parts: Vec<&str> = env.splitn(2, '=').collect();
            if parts.len() == 2 {
                child.env(parts[0], parts[1]);
            }
        }

        // 日志重定向（实时轮转）：将 stdout/stderr 设为 pipe，由守护进程写入旋转文件。
        // 这样才能做到运行中按大小轮转并让新日志继续写入原始 log_path。
        let use_rotating_logs = log_path.is_some();
        if use_rotating_logs {
            child.stdout(Stdio::piped());
            child.stderr(Stdio::piped());
        }

        // 启动子进程
        let mut child = child.spawn()
            .with_context(|| format!("Failed to start process: {}", name))?;

        let pid = Pid::from_raw(child.id().unwrap() as i32);
        info!("Process {} started with PID: {}", name, pid);

        // 更新实例状态
        instance.set_running(pid);

        // 保存 PID 文件
        self.save_pid_file(name, pid)?;

        // 启动日志写入任务（stdout/stderr -> rotating file）
        if let Some(path) = log_path {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("Failed to create log directory: {:?}", parent))?;
            }

            // Create the file eagerly so log readers won't race on NotFound.
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path);

            let rotator = LogRotator::new(path.clone(), log_rotation_size, log_rotation_keep)
                .with_context(|| format!("Failed to create log rotator for {:?}", path))?;

            let mut writer = rotator
                .create_rotating_file()
                .with_context(|| format!("Failed to create rotating log file for {:?}", path))?;

            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();

            // Blocking writer: avoids blocking the async runtime on file writes.
            tokio::task::spawn_blocking(move || {
                while let Some(buf) = rx.blocking_recv() {
                    if let Err(e) = writer.write_all(&buf) {
                        tracing::warn!("Failed writing log chunk: {}", e);
                        break;
                    }
                }
            });

            if let Some(mut out) = child.stdout.take() {
                let tx2 = tx.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    loop {
                        match out.read(&mut buf).await {
                            Ok(0) => break,
                            Ok(n) => {
                                let _ = tx2.send(buf[..n].to_vec());
                            }
                            Err(e) => {
                                tracing::debug!("stdout pipe read error: {}", e);
                                break;
                            }
                        }
                    }
                });
            }

            if let Some(mut err_pipe) = child.stderr.take() {
                let tx3 = tx.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    loop {
                        match err_pipe.read(&mut buf).await {
                            Ok(0) => break,
                            Ok(n) => {
                                let _ = tx3.send(buf[..n].to_vec());
                            }
                            Err(e) => {
                                tracing::debug!("stderr pipe read error: {}", e);
                                break;
                            }
                        }
                    }
                });
            }
        }

        Ok(())
    }

    /// 停止进程
    pub async fn stop_process(&mut self, name: &str) -> Result<()> {
        let instance = self.instances.get(name)
            .ok_or_else(|| anyhow::anyhow!("Process not found: {}", name))?;

        if instance.state == ProcessState::Down {
            warn!("Process {} is already stopped", name);
            return Ok(());
        }

        info!("Stopping process: {}", name);

        let pid = instance.pid.ok_or_else(|| anyhow::anyhow!("No PID for process: {}", name))?;

        // 发送 SIGTERM
        nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGTERM)
            .with_context(|| format!("Failed to send SIGTERM to {}", name))?;

        // 等待进程退出（最多 10 秒）
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(10);

        let mut stopped = false;
        let mut interval = tokio::time::interval(tokio::time::Duration::from_millis(100));

        while tokio::time::Instant::now() < deadline {
            interval.tick().await;

            // 检查进程是否还存在
            match nix::sys::signal::kill(pid, None) {
                Ok(_) => {
                    // 进程还存在
                    debug!("Process {} (PID {}) still running", name, pid);
                }
                Err(nix::errno::Errno::ESRCH) => {
                    // 进程不存在，已退出
                    debug!("Process {} (PID {}) has exited", name, pid);
                    stopped = true;
                    break;
                }
                Err(e) => {
                    error!("Error checking process {}: {:?}", name, e);
                    break;
                }
            }
        }

        // 如果还未退出，发送 SIGKILL
        if !stopped {
            warn!("Process {} did not exit gracefully, sending SIGKILL", name);
            nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGKILL)?;
            tokio::time::sleep(tokio::time::Duration::from_secs(1)).await;
        }

        // 执行 PostExec 钩子
        if let Some(ref post_exec) = instance.config.post_exec {
            debug!("Executing PostExec hook for {}", name);
            if let Err(e) = self.executor.execute_hook(post_exec).await {
                error!("PostExec hook failed for {}: {}", name, e);
            }
        }

        // 清理
        let instance = self.instances.get_mut(name).unwrap();
        instance.set_stopped();
        self.remove_pid_file(name)?;

        info!("Process {} stopped", name);
        Ok(())
    }

    /// 准备停止：在持锁时间内读取 PID/钩子并把状态标记为 shutting。
    ///
    /// 供 HTTP 层“后台 stop”使用，避免在全局 Mutex 下长时间等待。
    pub(crate) fn begin_stop(&mut self, name: &str) -> Result<Option<(Pid, Option<String>, PathBuf)>> {
        let Some(instance) = self.instances.get_mut(name) else {
            bail!("Process not found: {}", name);
        };

        if instance.state == ProcessState::Down {
            return Ok(None);
        }

        let pid = instance
            .pid
            .ok_or_else(|| anyhow::anyhow!("No PID for process: {}", name))?;

        instance.set_shutting();

        let post_exec = instance.config.post_exec.clone();
        let pid_file = self.pid_dir.join(format!("{}.pid", name));
        Ok(Some((pid, post_exec, pid_file)))
    }

    /// 完成停止：把实例标记为 down 并移除 PID 文件。
    pub(crate) fn finish_stop(&mut self, name: &str) -> Result<()> {
        let Some(instance) = self.instances.get_mut(name) else {
            bail!("Process not found: {}", name);
        };

        instance.set_stopped();
        // PID 文件清理应尽力而为：若目录权限问题，不应让 stop 整体失败。
        if let Err(e) = self.remove_pid_file(name) {
            warn!("Failed to remove PID file for {}: {}", name, e);
        }
        Ok(())
    }

    fn direct_dependents(&self, name: &str) -> Vec<String> {
        self.instances
            .values()
            .filter(|inst| inst.config.depends_on.iter().any(|d| d == name))
            .map(|inst| inst.name.clone())
            .collect()
    }

    fn collect_dependents_postorder(&self, name: &str, visited: &mut std::collections::HashSet<String>, out: &mut Vec<String>) {
        for dep in self.direct_dependents(name) {
            if visited.insert(dep.clone()) {
                self.collect_dependents_postorder(&dep, visited, out);
                out.push(dep);
            }
        }
    }

    /// 停止指定进程及其依赖它的所有进程（先停 dependents，再停自身）
    pub async fn stop_process_with_dependents(&mut self, name: &str) -> Result<()> {
        if !self.instances.contains_key(name) {
            bail!("Process not found: {}", name);
        }

        let mut visited = std::collections::HashSet::new();
        let mut dependents = Vec::new();
        self.collect_dependents_postorder(name, &mut visited, &mut dependents);

        for dep in dependents {
            if let Err(e) = self.stop_process(&dep).await {
                error!("Failed to stop dependent {} (requested by {}): {}", dep, name, e);
            }
        }

        self.stop_process(name).await
    }

    /// 按依赖关系停止所有进程（先停 dependents，再停 dependencies）
    pub async fn stop_all_with_dependencies(&mut self) {
        let configs: Vec<ProcessConfig> = self.instances.values().map(|i| i.config.clone()).collect();
        let resolver = DependencyResolver::new(configs);

        let order = resolver.resolve_startup_order().unwrap_or_else(|_| {
            // 极端情况下（循环依赖），退化为任意顺序
            self.instances.keys().cloned().collect()
        });

        for name in order.into_iter().rev() {
            if let Err(e) = self.stop_process(&name).await {
                error!("Failed to stop {} during shutdown: {}", name, e);
            }
        }
    }

    pub async fn wait_for_up(&self, name: &str, timeout: Duration) -> Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            let state = self.get_status(name).ok_or_else(|| anyhow::anyhow!("Process not found: {}", name))?;
            if state == ProcessState::Up {
                return Ok(true);
            }
            if state == ProcessState::DepsMissing {
                return Ok(false);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    pub async fn wait_for_down(&self, name: &str, timeout: Duration) -> Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            let state = self.get_status(name).ok_or_else(|| anyhow::anyhow!("Process not found: {}", name))?;
            if state == ProcessState::Down {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// 重启进程
    pub async fn restart_process(&mut self, name: &str) -> Result<()> {
        info!("Restarting process: {}", name);

        // 如果进程正在运行，先停止
        if self.instances.get(name).map(|i| i.state.is_active()).unwrap_or(false) {
            self.stop_process(name).await?;
        }

        // 启动进程
        self.start_process(name).await?;

        Ok(())
    }

    /// 获取进程状态
    pub fn get_status(&self, name: &str) -> Option<ProcessState> {
        self.instances.get(name).map(|i| i.state)
    }

    /// 获取所有进程名称
    pub fn get_process_names(&self) -> Vec<String> {
        self.instances.keys().cloned().collect()
    }

    /// 获取进程实例
    pub fn get_instance(&self, name: &str) -> Option<&ProcessInstance> {
        self.instances.get(name)
    }

    /// 获取所有进程实例
    pub fn get_all_instances(&self) -> Vec<&ProcessInstance> {
        self.instances.values().collect()
    }

    /// 移除进程
    pub fn remove_process(&mut self, name: &str) -> Result<()> {
        if let Some(instance) = self.instances.remove(name) {
            // 如果进程正在运行，先停止
            if instance.state.is_active() {
                // 注意：这里需要在异步上下文中调用，但我们目前不在异步方法中
                warn!("Removing running process {}. It should be stopped first.", name);
            }

            info!("Removed process: {}", name);
        }

        Ok(())
    }

    /// 更新进程配置
    pub fn update_config(&mut self, name: &str, new_config: ProcessConfig) -> Result<()> {
        if let Some(instance) = self.instances.get_mut(name) {
            instance.config = new_config;
            info!("Updated config for process: {}", name);
            Ok(())
        } else {
            bail!("Process not found: {}", name);
        }
    }

    /// 保存 PID 文件
    fn save_pid_file(&self, name: &str, pid: Pid) -> Result<()> {
        let pid_file = self.pid_dir.join(format!("{}.pid", name));
        std::fs::write(&pid_file, format!("{}", pid))
            .with_context(|| format!("Failed to write PID file: {:?}", pid_file))?;
        debug!("Saved PID file: {:?}", pid_file);
        Ok(())
    }

    /// 移除 PID 文件
    fn remove_pid_file(&self, name: &str) -> Result<()> {
        let pid_file = self.pid_dir.join(format!("{}.pid", name));
        std::fs::remove_file(&pid_file)
            .with_context(|| format!("Failed to remove PID file: {:?}", pid_file))?;
        debug!("Removed PID file: {:?}", pid_file);
        Ok(())
    }

    /// 从 PID 文件读取 PID
    pub fn read_pid_file(&self, name: &str) -> Result<Option<Pid>> {
        let pid_file = self.pid_dir.join(format!("{}.pid", name));

        match std::fs::read_to_string(&pid_file) {
            Ok(content) => {
                let pid_val: i32 = content.trim().parse()
                    .with_context(|| format!("Invalid PID in file: {:?}", pid_file))?;
                Ok(Some(Pid::from_raw(pid_val)))
            }
            Err(_) => Ok(None),
        }
    }

    /// Start process with automatic dependency handling
    async fn start_process_with_deps_inner(&mut self, name: &str, wait_for_ready: bool) -> Result<()> {
        let instance = self.instances.get_mut(name)
            .ok_or_else(|| anyhow::anyhow!("Process not found: {}", name))?;

        // Get dependencies list
        let deps = instance.config.depends_on.clone();
        // Note: instance reference is automatically dropped here

        // Phase 1: Start all dependencies recursively
        for dep_name in &deps {
            // Check if dependency exists in manager
            if !self.instances.contains_key(dep_name) {
                error!("Dependency '{}' for '{}' does not exist in configuration", dep_name, name);

                // Mark this process as deps-missing and stop
                let instance = self.instances.get_mut(name).unwrap();
                instance.set_deps_missing();
                return Err(anyhow::anyhow!(
                    "Process {} has missing dependency '{}', marked as deps-missing",
                    name, dep_name
                ));
            }

            // Check if dependency is already ready
            if !self.is_process_ready(dep_name).await {
                info!("Starting dependency {} for {}", dep_name, name);

                // Try to start dependency, if it fails due to deps-missing, propagate the error
                match Box::pin(self.start_process_with_deps_inner(dep_name, wait_for_ready)).await {
                    Ok(_) => {
                        // Only wait for dependency if requested
                        if wait_for_ready {
                            info!("Waiting for dependency {} to be ready", dep_name);
                            self.wait_for_ready_indefinite(dep_name).await?;
                        }
                    }
                    Err(e) => {
                        // Dependency failed to start (likely deps-missing)
                        error!("Failed to start dependency '{}' for '{}': {}", dep_name, name, e);

                        // Mark this process as deps-missing
                        let instance = self.instances.get_mut(name).unwrap();
                        instance.set_deps_missing();

                        return Err(anyhow::anyhow!(
                            "Process {} cannot start due to missing dependency '{}'",
                            name, dep_name
                        ));
                    }
                }
            }
        }

        // Phase 2: Start this process
        self.start_process(name).await?;

        // Phase 3: If this process has ready_check and wait_for_ready is true, wait for it
        if wait_for_ready {
            if let Some(ready_check) = self.get_ready_check(name) {
                ReadyCheckExecutor::wait_until_ready(&ready_check, name).await?;
            }
        }

        Ok(())
    }

    /// Start process with automatic dependency handling (wait for ready check)
    pub async fn start_process_with_deps(&mut self, name: &str) -> Result<()> {
        Box::pin(self.start_process_with_deps_inner(name, true)).await
    }

    /// Start process with automatic dependency handling (don't wait for ready check)
    pub async fn start_process_with_deps_no_wait(&mut self, name: &str) -> Result<()> {
        Box::pin(self.start_process_with_deps_inner(name, false)).await
    }

    /// Check if process is ready (running and passed ready_check if configured)
    async fn is_process_ready(&self, name: &str) -> bool {
        if let Some(instance) = self.instances.get(name) {
            // Only Up state is considered ready
            // Note: DepsMissing processes are NOT ready
            if instance.state != ProcessState::Up {
                return false;
            }
            // If ready_check is configured, we could verify it here
            // For simplicity, trust the Up state
            true
        } else {
            false
        }
    }

    /// Wait for process to become ready (indefinitely)
    async fn wait_for_ready_indefinite(&self, name: &str) -> Result<()> {
        loop {
            if self.is_process_ready(name).await {
                info!("Dependency {} is ready", name);
                return Ok(());
            }

            tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
            debug!("Waiting for {} to be ready...", name);
        }
    }

    /// Get ready_check configuration for a process
    fn get_ready_check(&self, name: &str) -> Option<crate::config::parser::ReadyCheck> {
        self.instances.get(name)
            .and_then(|i| i.config.ready_check.clone())
    }

    /// Send signal to a running process
    pub async fn send_signal(&mut self, name: &str, signal_str: &str) -> Result<()> {
        let instance = self.instances.get(name)
            .ok_or_else(|| anyhow::anyhow!("Process not found: {}", name))?;

        if instance.state != ProcessState::Up {
            bail!("Process {} is not running (state: {})", name, instance.state.as_str());
        }

        let pid = instance.pid
            .ok_or_else(|| anyhow::anyhow!("No PID for process: {}", name))?;

        // Parse signal
        let signal = self.parse_signal(signal_str)?;

        info!("Sending {} to process {} (PID {})", signal_str, name, pid);

        nix::sys::signal::kill(pid, signal)
            .with_context(|| format!("Failed to send signal to {}", name))?;

        Ok(())
    }

    /// Parse signal string to nix signal
    fn parse_signal(&self, signal_str: &str) -> Result<nix::sys::signal::Signal> {
        use nix::sys::signal::*;

        // Try parsing as number first
        if let Ok(num) = signal_str.parse::<i32>() {
            return Ok(unsafe { std::mem::transmute(num) });
        }

        // Parse as name (with or without SIG prefix)
        let signal_name = signal_str.to_uppercase();
        let signal_name = signal_name.strip_prefix("SIG").unwrap_or(&signal_name);

        match signal_name {
            "HUP" => Ok(SIGHUP),
            "INT" => Ok(SIGINT),
            "QUIT" => Ok(SIGQUIT),
            "ILL" => Ok(SIGILL),
            "TRAP" => Ok(SIGTRAP),
            "ABRT" => Ok(SIGABRT),
            "BUS" => Ok(SIGBUS),
            "FPE" => Ok(SIGFPE),
            "KILL" => Ok(SIGKILL),
            "USR1" => Ok(SIGUSR1),
            "SEGV" => Ok(SIGSEGV),
            "USR2" => Ok(SIGUSR2),
            "PIPE" => Ok(SIGPIPE),
            "ALRM" => Ok(SIGALRM),
            "TERM" => Ok(SIGTERM),
            "CHLD" => Ok(SIGCHLD),
            "CONT" => Ok(SIGCONT),
            "STOP" => Ok(SIGSTOP),
            "TSTP" => Ok(SIGTSTP),
            "TTIN" => Ok(SIGTTIN),
            "TTOU" => Ok(SIGTTOU),
            "URG" => Ok(SIGURG),
            "XCPU" => Ok(SIGXCPU),
            "XFSZ" => Ok(SIGXFSZ),
            "VTALRM" => Ok(SIGVTALRM),
            "PROF" => Ok(SIGPROF),
            "WINCH" => Ok(SIGWINCH),
            "IO" => Ok(SIGIO),
            "PWR" => Ok(SIGPWR),
            "SYS" => Ok(SIGSYS),
            _ => bail!("Unknown signal: {}", signal_str),
        }
    }
}
