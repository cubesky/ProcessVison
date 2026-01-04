//! 配置管理模块
//!
//! 负责加载、解析和管理进程配置文件。

pub mod parser;
pub mod loader;
pub mod deps;

pub use deps::DependencyResolver;
