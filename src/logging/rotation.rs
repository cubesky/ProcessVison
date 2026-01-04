//! 日志轮转
//!
//! 负责基于文件大小的日志轮转。

use anyhow::Result;
use file_rotate::{ContentLimit, FileRotate, suffix};
use file_rotate::compression::Compression;
use std::path::PathBuf;

/// 日志轮转器
pub struct LogRotator {
    log_path: PathBuf,
    max_size: u64,
    keep_count: usize,
}

impl LogRotator {
    /// 创建新的日志轮转器
    pub fn new(log_path: PathBuf, max_size: u64, keep_count: usize) -> Result<Self> {
        // 确保日志目录存在
        if let Some(parent) = log_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        Ok(Self {
            log_path,
            max_size,
            keep_count,
        })
    }

    /// 创建轮转日志文件
    pub fn create_rotating_file(&self) -> Result<FileRotate<suffix::AppendCount>> {
        let rotator = FileRotate::new(
            self.log_path.clone(),
            suffix::AppendCount::new(self.keep_count),
            ContentLimit::Bytes(self.max_size as usize),
            Compression::None,
            None,
        );

        Ok(rotator)
    }
}
