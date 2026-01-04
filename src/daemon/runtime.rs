//! 守护进程运行时
//!
//! 负责守护进程的初始化和主循环。

use crate::config::loader::ConfigLoader;
use crate::config::deps::DependencyResolver;
use crate::process::manager::ProcessManager;
use crate::ipc::http_server::HttpServer;
use crate::ipc::control::DaemonCommand;
use anyhow::{Result, Context};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};
use tokio::sync::Mutex;
use tracing::{info, error};

/// 守护进程运行时
pub struct DaemonRuntime {
    config_loader: ConfigLoader,
    process_manager: Arc<Mutex<ProcessManager>>,
    http_server: HttpServer,
}

impl DaemonRuntime {
    /// 创建新的守护进程运行时
    pub fn new(
        config_dir: PathBuf,
        pid_dir: PathBuf,
        bind_addr: String,
    ) -> Result<Self> {
        let config_loader = ConfigLoader::new(config_dir)?;
        let process_manager = ProcessManager::new(pid_dir)?;
        let http_server = HttpServer::new(bind_addr)?;

        Ok(Self {
            config_loader,
            process_manager: Arc::new(Mutex::new(process_manager)),
            http_server,
        })
    }

    /// 启动守护进程
    pub async fn start(&mut self) -> Result<()> {
        info!("Starting Process-Vison daemon");

        // 加载所有配置
        let configs = self.config_loader.load_all()?;
        info!("Loaded {} process configurations", configs.len());

        // 检查循环依赖（缺失依赖不阻塞）
        let resolver = DependencyResolver::new(configs.clone());
        resolver.check_circular_dependencies()
            .with_context(|| "Circular dependency detected")?;

        // 获取拓扑排序的启动顺序（缺失依赖不阻塞）
        let startup_order = resolver.resolve_startup_order()
            .with_context(|| "Failed to resolve startup order")?;

        info!("Startup order: {:?}", startup_order);

        // 添加所有进程到管理器
        let mut manager = self.process_manager.lock().await;
        for config in &configs {
            manager.add_process(config.clone());
        }

        // 标记缺失依赖为 deps-missing（不阻塞 daemon 启动）
        manager.refresh_deps_missing();

        // 按照依赖顺序启动进程
        for process_name in &startup_order {
            let config = configs.iter()
                .find(|c| &c.name == process_name)
                .unwrap();

            if config.auto_start {
                info!("Auto-starting process: {}", process_name);
                if let Err(e) = manager.start_process_with_deps_no_wait(process_name).await {
                    error!("Failed to start {}: {}", process_name, e);
                    // 继续处理其他进程 - 依赖进程会无限期等待
                }
            }
        }
        drop(manager);

        let (cmd_tx, mut cmd_rx) = mpsc::channel::<DaemonCommand>(16);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        // 启动 HTTP 服务器（支持优雅关闭）
        info!("Starting HTTP server");
        let replacement = HttpServer::new(self.http_server.bind_addr().to_string())?;
        let http_server = std::mem::replace(&mut self.http_server, replacement);
        let server_fut = http_server.run(self.process_manager.clone(), cmd_tx, shutdown_rx);
        tokio::pin!(server_fut);

        loop {
            tokio::select! {
                res = &mut server_fut => {
                    // server 退出也要停止所有进程，避免遗留
                    if let Err(e) = res {
                        error!("HTTP server exited with error: {}", e);
                    }
                    let mut mgr = self.process_manager.lock().await;
                    mgr.stop_all_with_dependencies().await;
                    break;
                }
                _ = tokio::signal::ctrl_c() => {
                    info!("Ctrl+C received, shutting down");
                    let _ = shutdown_tx.send(true);
                    let mut mgr = self.process_manager.lock().await;
                    mgr.stop_all_with_dependencies().await;
                    break;
                }
                Some(cmd) = cmd_rx.recv() => {
                    match cmd {
                        DaemonCommand::Reload { reply } => {
                            let result = self.reload_config().await;
                            let _ = reply.send(result);
                        }
                        DaemonCommand::Shutdown { reply } => {
                            let _ = shutdown_tx.send(true);
                            let _ = reply.send(());
                            let mut mgr = self.process_manager.lock().await;
                            mgr.stop_all_with_dependencies().await;
                            break;
                        }
                    }
                }
            }
        }

        Ok(())
    }

    /// 重新加载配置
    pub async fn reload_config(&mut self) -> Result<()> {
        info!("Reloading configuration");

        // IMPORTANT: snapshot current configs BEFORE reload().
        // reload() updates the loader's internal map, so diffing against it after reload
        // would incorrectly show no changes.
        let old_configs = self.config_loader.get_all();
        let new_configs = self.config_loader.reload()?;
        let diff = crate::config::loader::ConfigLoader::diff_between(&old_configs, &new_configs);

        let mut manager = self.process_manager.lock().await;

        // 停止已删除的进程
        for name in &diff.removed {
            info!("Stopping removed process: {}", name);
            if let Err(e) = manager.stop_process_with_dependents(name).await {
                error!("Failed to stop {}: {}", name, e);
            }
            manager.remove_process(name)?;
        }

        // 添加新进程
        for config in &diff.added {
            manager.add_process(config.clone());
            info!("Added new process: {}", config.name);

            if config.auto_start {
                info!("Auto-starting new process: {}", config.name);
                if let Err(e) = manager.start_process_with_deps_no_wait(&config.name).await {
                    error!("Failed to start {}: {}", config.name, e);
                }
            }
        }

        // 更新修改的进程配置
        for config in &diff.modified {
            manager.update_config(&config.name, config.clone())?;
            info!("Updated config for process: {}", config.name);

            // 如果配置了 auto_start 且进程当前未运行,则启动它
            if config.auto_start {
                if let Some(instance) = manager.get_instance(&config.name) {
                    if !instance.state.is_active() {
                        info!("Auto-starting modified process: {}", config.name);
                        if let Err(e) = manager.start_process_with_deps_no_wait(&config.name).await {
                            error!("Failed to start {}: {}", config.name, e);
                        }
                    }
                }
            }
        }

        // reload 后刷新 deps-missing 状态
        manager.refresh_deps_missing();

        info!("Configuration reloaded");
        Ok(())
    }
}
