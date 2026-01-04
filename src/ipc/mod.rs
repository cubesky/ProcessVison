//! 进程间通信模块
//!
//! 负责客户端和守护进程之间的通信。

pub mod protocol;
pub mod server;
pub mod client;
pub mod http_server;
pub mod control;
