//! Daemon 控制命令（供 HTTP API 触发 reload/shutdown 等）

use anyhow::Result;
use tokio::sync::oneshot;

pub enum DaemonCommand {
    Reload {
        reply: oneshot::Sender<Result<()>>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}
