//! 配置加载器
//!
//! 负责从目录加载和管理所有进程配置。

use crate::config::parser::ProcessConfig;
use anyhow::{Result, Context};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tracing::{info, error};

/// 配置加载器
pub struct ConfigLoader {
    /// 配置目录路径
    config_dir: PathBuf,
    /// 当前加载的配置
    configs: HashMap<String, ProcessConfig>,
}

impl ConfigLoader {
    /// 创建新的配置加载器
    pub fn new(config_dir: PathBuf) -> Result<Self> {
        // 确保配置目录存在
        if !config_dir.exists() {
            std::fs::create_dir_all(&config_dir)
                .with_context(|| format!("Failed to create config directory: {:?}", config_dir))?;
            info!("Created config directory: {:?}", config_dir);
        }

        Ok(Self {
            config_dir,
            configs: HashMap::new(),
        })
    }

    /// 加载目录中的所有配置文件
    pub fn load_all(&mut self) -> Result<Vec<ProcessConfig>> {
        let mut configs = Vec::new();

        // 读取目录中的所有条目
        let entries = std::fs::read_dir(&self.config_dir)
            .with_context(|| format!("Failed to read config directory: {:?}", self.config_dir))?;

        for entry in entries {
            let entry = entry?;
            let path = entry.path();

            // 只处理 .toml 文件
            if path.extension().and_then(|s| s.to_str()) != Some("toml") {
                continue;
            }

            // 加载配置文件
            match ProcessConfig::from_file(&path) {
                Ok(config) => {
                    info!("Loaded config: {} from {:?}", config.name, path);
                    configs.push(config);
                }
                Err(e) => {
                    error!("Failed to load config from {:?}: {}", path, e);
                    // 继续加载其他文件
                }
            }
        }

        // 更新内部配置存储
        self.configs.clear();
        for config in &configs {
            self.configs.insert(config.name.clone(), config.clone());
        }

        info!("Loaded {} process configurations", configs.len());
        Ok(configs)
    }

    /// 重新加载配置
    pub fn reload(&mut self) -> Result<Vec<ProcessConfig>> {
        info!("Reloading configurations from: {:?}", self.config_dir);
        self.load_all()
    }

    /// 获取所有当前配置
    pub fn get_all(&self) -> Vec<ProcessConfig> {
        self.configs.values().cloned().collect()
    }

    /// 获取指定名称的配置
    pub fn get(&self, name: &str) -> Option<ProcessConfig> {
        self.configs.get(name).cloned()
    }

    /// 获取所有配置名称
    pub fn get_names(&self) -> Vec<String> {
        self.configs.keys().cloned().collect()
    }

    /// 比较新旧配置，返回需要添加、删除和更新的配置
    pub fn diff_configs(&self, new_configs: &[ProcessConfig]) -> ConfigDiff {
        Self::diff_between(&self.get_all(), new_configs)
    }

    /// 比较两组配置（显式传入 old/new），用于 reload 前后计算差异。
    pub fn diff_between(old_configs: &[ProcessConfig], new_configs: &[ProcessConfig]) -> ConfigDiff {
        let old_map: HashMap<&str, &ProcessConfig> = old_configs
            .iter()
            .map(|c| (c.name.as_str(), c))
            .collect();
        let new_map: HashMap<&str, &ProcessConfig> = new_configs
            .iter()
            .map(|c| (c.name.as_str(), c))
            .collect();

        let old_names: std::collections::HashSet<&str> = old_map.keys().copied().collect();
        let new_names: std::collections::HashSet<&str> = new_map.keys().copied().collect();

        let removed: Vec<String> = old_names
            .difference(&new_names)
            .map(|s| s.to_string())
            .collect();

        let added: Vec<ProcessConfig> = new_names
            .difference(&old_names)
            .filter_map(|name| new_map.get(name).copied())
            .map(|c| c.clone())
            .collect();

        let modified: Vec<ProcessConfig> = new_configs
            .iter()
            .filter(|new_config| {
                old_map
                    .get(new_config.name.as_str())
                    .is_some_and(|old_config| *old_config != *new_config)
            })
            .cloned()
            .collect();

        ConfigDiff { added, removed, modified }
    }

    /// 获取配置目录路径
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }
}

/// 配置差异
#[derive(Debug)]
pub struct ConfigDiff {
    /// 新增的配置
    pub added: Vec<ProcessConfig>,
    /// 删除的配置名称
    pub removed: Vec<String>,
    /// 修改的配置
    pub modified: Vec<ProcessConfig>,
}

impl ConfigDiff {
    /// 判断是否有变化
    pub fn has_changes(&self) -> bool {
        !self.added.is_empty() || !self.removed.is_empty() || !self.modified.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::io::Write;

    fn create_test_config_dir() -> anyhow::Result<PathBuf> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("process-vison-test-{}", unique));
        fs::create_dir_all(&temp_dir)?;

        // 创建测试配置文件
        let config1 = temp_dir.join("service1.toml");
        let mut file1 = File::create(&config1)?;
        writeln!(
            file1,
            r#"
            name = "service1"
            command = "/usr/bin/service1"
            auto_start = true
        "#
        )?;

        let config2 = temp_dir.join("service2.toml");
        let mut file2 = File::create(&config2)?;
        writeln!(
            file2,
            r#"
            name = "service2"
            command = "/usr/bin/service2"
            auto_start = false
        "#
        )?;

        Ok(temp_dir)
    }

    #[test]
    fn test_load_configs() {
        let config_dir = create_test_config_dir().unwrap();
        let mut loader = ConfigLoader::new(config_dir).unwrap();

        let configs = loader.load_all().unwrap();
        assert_eq!(configs.len(), 2);

        let service1 = loader.get("service1").unwrap();
        assert_eq!(service1.command, "/usr/bin/service1");
        assert!(service1.auto_start);

        let service2 = loader.get("service2").unwrap();
        assert!(!service2.auto_start);
    }

    #[test]
    fn test_diff_configs() {
        let config_dir = create_test_config_dir().unwrap();
        let mut loader = ConfigLoader::new(config_dir).unwrap();
        loader.load_all().unwrap();

        // 创建新配置
        let new_configs = vec![
            ProcessConfig {
                name: "service1".to_string(),
                command: "/usr/bin/service1".to_string(),
                args: vec![],
                working_dir: None,
                environment: vec![],
                log_path: None,
                log_rotation_size: 100 * 1024 * 1024,
                log_rotation_keep: 5,
                auto_start: true,
                auto_restart: true, // 修改
                restart_max_backoff: 10,
                pre_exec: None,
                post_exec: None,
                pid_file: None,
                user: None,
                group: None,
                nice: None,
                depends_on: vec![],
                ready_check: None,
            },
            ProcessConfig {
                name: "service3".to_string(), // 新增
                command: "/usr/bin/service3".to_string(),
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
            },
        ];

        let diff = loader.diff_configs(&new_configs);

        // service1 被修改
        assert_eq!(diff.modified.len(), 1);
        assert_eq!(diff.modified[0].name, "service1");

        // service2 被删除
        assert_eq!(diff.removed.len(), 1);
        assert_eq!(diff.removed[0], "service2");

        // service3 是新增
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].name, "service3");
    }

    #[test]
    fn test_reload_diff_detects_added_files() {
        let config_dir = create_test_config_dir().unwrap();
        let mut loader = ConfigLoader::new(config_dir.clone()).unwrap();

        loader.load_all().unwrap();
        let old_snapshot = loader.get_all();

        // Add a new config file after initial load
        let config3 = config_dir.join("service3.toml");
        let mut file3 = File::create(&config3).unwrap();
        writeln!(
            file3,
            r#"
            name = "service3"
            command = "/usr/bin/service3"
            auto_start = false
        "#
        )
        .unwrap();

        let new_configs = loader.reload().unwrap();
        let diff = ConfigLoader::diff_between(&old_snapshot, &new_configs);

        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].name, "service3");
        assert!(diff.removed.is_empty());
    }
}
