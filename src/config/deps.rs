//! 依赖解析和拓扑排序
//!
//! 负责解析进程依赖关系并计算启动顺序。

use crate::config::parser::ProcessConfig;
use anyhow::{Result, bail};
use std::collections::{HashMap, HashSet};
use tracing::debug;

/// 依赖解析器
pub struct DependencyResolver {
    /// 所有配置
    configs: HashMap<String, ProcessConfig>,
}

impl DependencyResolver {
    /// 创建新的依赖解析器
    pub fn new(configs: Vec<ProcessConfig>) -> Self {
        let configs: HashMap<_, _> = configs
            .into_iter()
            .map(|c| (c.name.clone(), c))
            .collect();

        Self { configs }
    }

    /// 计算启动顺序（拓扑排序）
    pub fn resolve_startup_order(&self) -> Result<Vec<String>> {
        let mut order = Vec::new();
        let mut visited = HashSet::new();
        let mut visiting = HashSet::new();

        for name in self.configs.keys() {
            self.visit(name, &mut order, &mut visited, &mut visiting)?;
        }

        debug!("Resolved startup order: {:?}", order);
        Ok(order)
    }

    /// 深度优先访问节点
    fn visit(
        &self,
        name: &str,
        order: &mut Vec<String>,
        visited: &mut HashSet<String>,
        visiting: &mut HashSet<String>,
    ) -> Result<()> {
        if visited.contains(name) {
            return Ok(());
        }

        if visiting.contains(name) {
            bail!("Circular dependency detected involving: {}", name);
        }

        visiting.insert(name.to_string());

        // 先访问依赖
        if let Some(config) = self.configs.get(name) {
            for dep in &config.depends_on {
                // 缺失依赖不阻塞解析：跳过即可，后续由 ProcessManager 标记 deps-missing
                if self.configs.contains_key(dep) {
                    self.visit(dep, order, visited, visiting)?;
                }
            }
        }

        visiting.remove(name);
        visited.insert(name.to_string());
        order.push(name.to_string());

        Ok(())
    }

    /// 获取进程的所有依赖（包括传递依赖）
    pub fn get_all_dependencies(&self, name: &str) -> Result<HashSet<String>> {
        let mut deps = HashSet::new();
        self.collect_dependencies(name, &mut deps)?;
        Ok(deps)
    }

    /// 递归收集依赖
    fn collect_dependencies(&self, name: &str, deps: &mut HashSet<String>) -> Result<()> {
        if let Some(config) = self.configs.get(name) {
            for dep in &config.depends_on {
                if !deps.contains(dep) {
                    deps.insert(dep.clone());
                    self.collect_dependencies(dep, deps)?;
                }
            }
        }
        Ok(())
    }

    /// 检查是否有循环依赖
    pub fn check_circular_dependencies(&self) -> Result<()> {
        for name in self.configs.keys() {
            let mut visited = HashSet::new();
            let mut path = Vec::new();
            self.check_cycle(name, &mut visited, &mut path)?;
        }
        Ok(())
    }

    fn check_cycle(
        &self,
        name: &str,
        visited: &mut HashSet<String>,
        path: &mut Vec<String>,
    ) -> Result<()> {
        if path.contains(&name.to_string()) {
            path.push(name.to_string());
            bail!(
                "Circular dependency detected: {}",
                path.join(" -> ")
            );
        }

        if visited.contains(name) {
            return Ok(());
        }

        visited.insert(name.to_string());
        path.push(name.to_string());

        if let Some(config) = self.configs.get(name) {
            for dep in &config.depends_on {
                // 缺失依赖不参与循环检测
                if self.configs.contains_key(dep) {
                    self.check_cycle(dep, visited, path)?;
                }
            }
        }

        path.pop();
        Ok(())
    }

    /// 获取所有依赖此进程的进程列表
    pub fn get_dependents(&self, name: &str) -> Vec<String> {
        self.configs
            .values()
            .filter(|c| c.depends_on.contains(&name.to_string()))
            .map(|c| c.name.clone())
            .collect()
    }

    /// 列出每个进程的缺失依赖（缺失依赖不阻塞解析，但需要最终显示为 deps-missing）
    pub fn missing_dependencies(&self) -> HashMap<String, Vec<String>> {
        let mut out = HashMap::new();
        for (name, cfg) in &self.configs {
            let missing: Vec<String> = cfg
                .depends_on
                .iter()
                .filter(|dep| !self.configs.contains_key(*dep))
                .cloned()
                .collect();
            if !missing.is_empty() {
                out.insert(name.clone(), missing);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_config(name: &str, deps: Vec<&str>) -> ProcessConfig {
        ProcessConfig {
            name: name.to_string(),
            command: format!("/usr/bin/{}", name),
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
            depends_on: deps.iter().map(|s| s.to_string()).collect(),
            ready_check: None,
        }
    }

    #[test]
    fn test_simple_dependency() {
        let configs = vec![
            create_test_config("a", vec![]),
            create_test_config("b", vec!["a"]),
        ];

        let resolver = DependencyResolver::new(configs);
        let order = resolver.resolve_startup_order().unwrap();

        assert!(order.iter().position(|x| x == "a") < order.iter().position(|x| x == "b"));
    }

    #[test]
    fn test_complex_dependency() {
        let configs = vec![
            create_test_config("a", vec![]),
            create_test_config("b", vec!["a"]),
            create_test_config("c", vec!["a"]),
            create_test_config("d", vec!["b", "c"]),
        ];

        let resolver = DependencyResolver::new(configs);
        let order = resolver.resolve_startup_order().unwrap();

        let pos_a = order.iter().position(|x| x == "a").unwrap();
        let pos_b = order.iter().position(|x| x == "b").unwrap();
        let pos_c = order.iter().position(|x| x == "c").unwrap();
        let pos_d = order.iter().position(|x| x == "d").unwrap();

        assert!(pos_a < pos_b);
        assert!(pos_a < pos_c);
        assert!(pos_b < pos_d);
        assert!(pos_c < pos_d);
    }

    #[test]
    fn test_circular_dependency() {
        let configs = vec![
            create_test_config("a", vec!["b"]),
            create_test_config("b", vec!["a"]),
        ];

        let resolver = DependencyResolver::new(configs);
        assert!(resolver.resolve_startup_order().is_err());
    }

    #[test]
    fn test_missing_dependency() {
        let configs = vec![
            create_test_config("a", vec![]),
            create_test_config("b", vec!["c"]), // c doesn't exist
        ];

        let resolver = DependencyResolver::new(configs);
        // 缺失依赖不阻塞拓扑排序
        assert!(resolver.resolve_startup_order().is_ok());
        let missing = resolver.missing_dependencies();
        assert_eq!(missing.get("b").unwrap(), &vec!["c".to_string()]);
    }
}
