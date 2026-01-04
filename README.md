# Process-Vison

一个基于 Rust 开发的 Linux 进程长时间运行管理工具，适用于容器环境。

## 功能特性

### 核心功能
- ✅ **配置文件管理**: 通过 TOML 配置文件管理进程
- ✅ **进程生命周期管理**: 启动、停止、重启进程
- ✅ **崩溃自动恢复**: 进程崩溃时自动重启，支持指数避让策略
- ✅ **日志管理**: 日志重定向和基于大小的日志轮转
- ✅ **生命周期钩子**: 支持 PreExec 和 PostExec 命令
- ✅ **配置热重载**: 动态增删进程配置
- ✅ **CLI 工具**: 完整的命令行工具控制所有功能
- ✅ **容器友好**: 设计用于在 Podman/Docker 中运行

### 🆕 高级功能
- ✨ **进程依赖管理**: 自动处理进程间的依赖关系
- ✨ **ReadyCheck 健康检查**: 通过外部脚本验证进程就绪状态
- ✨ **增强的状态系统**: down, prepare, up, shutting, backoff, wait-deps
- ✨ **信号发送**: 通过 CLI 向进程发送 Unix 信号

详细文档请参见 [FEATURES.md](FEATURES.md)

## 安装

### 从 GitHub Release 下载（推荐）

- 发布流程：推送 tag（例如 `v0.1.0`）后，由 GitHub Actions 自动编译并创建 GitHub Release。
- 详细步骤见 [RELEASING.md](RELEASING.md)

### 从源码编译

```bash
# 克隆仓库
git clone https://github.com/cubesky/ProcessVision.git
cd ProcessVision

# 编译
cargo build --release

# 安装
sudo cp target/release/process-vison /usr/local/bin/
```

### 使用 Docker

```bash
docker build -t process-vison:latest .
```

## 配置

配置文件位于 `/etc/process-vison/process.d/` 目录，使用 TOML 格式：

```toml
name = "my-service"

command = "/usr/bin/my-service"
args = ["--port", "8080"]
working_dir = "/var/www"

environment = [
    "LOG_LEVEL=info",
]

auto_start = true
auto_restart = true
restart_max_backoff = 10

log_path = "/var/log/process-vison/my-service.log"
log_rotation_size = 104857600  # 100MB
log_rotation_keep = 5
```

## 使用

### 启动守护进程

```bash
sudo process-vison daemon
```

### 管理进程

```bash
# 启动进程
process-vison start my-service

# 停止进程
process-vison stop my-service

# 重启进程
process-vison restart my-service

# 发送信号
process-vison signal my-service SIGHUP
process-vison signal my-service SIGTERM
process-vison signal my-service 15  # 使用信号编号

# 查看状态
process-vison status

# 查看日志
process-vison logs my-service

# 列出所有服务
process-vison list

# 重新加载配置
process-vison reload

# 关闭守护进程
process-vison shutdown
```

### 依赖和健康检查示例

`/etc/process-vison/process.d/database.toml`

```toml
name = "database"
command = "/usr/bin/postgres"
auto_start = false
auto_restart = true

[ready_check]
command = "/usr/bin/pg_isready -h localhost"
interval_secs = 5
timeout_secs = 60
```

`/etc/process-vison/process.d/webapp.toml`

```toml
name = "webapp"
command = "/usr/bin/node"
args = ["server.js"]
depends_on = ["database"]
auto_start = false
auto_restart = true

[ready_check]
command = "/usr/bin/curl -f http://localhost:3000/health || exit 1"
interval_secs = 2
timeout_secs = 30
```

## 依赖启停与自动等待逻辑（重要）

### 依赖声明（depends_on）

- 每个进程可以通过 `depends_on = ["depA", "depB"]` 声明依赖。
- 依赖被视为“启动前置条件”：启动一个进程时，会先启动它的依赖链。
- 依赖数组的顺序会被保留（用于计算启动顺序时的遍历顺序）。

### 启动逻辑（start：自动启动依赖并等待）

- `process-vison start <name>` 是非阻塞的：CLI/HTTP 会立即返回 `Start requested ...`。
- 守护进程会在后台完成真正的启动序列：
  - 计算 `<name>` 的依赖启动顺序（拓扑展开；检测循环依赖并报错）。
  - 按顺序逐个处理（先 dependencies，再目标进程）：
    - 若进程尚未处于 `up`，先启动它。
    - 若该进程配置了 `ready_check`，会在后台等待 ready-check 成功后，才继续启动下一个（也就是“自动依赖等待”）。

说明：当前实现中，进程在 fork/exec 成功后会很快标记为 `up`；`ready_check` 作为“依赖链继续推进”的门槛在后台执行。若你需要显式等待，请使用下面的 `wait-for-*`。

### 停止逻辑（stop：先停 dependents，再停自身）

- `process-vison stop <name>` 是非阻塞的：CLI/HTTP 会立即返回 `Stop requested ...`。
- 守护进程会在后台按以下顺序停止：
  - 先停止所有“依赖于 `<name>` 的进程”（dependents，反向依赖），再停止 `<name>` 自身。
  - 每个进程的停止策略：`SIGTERM` → 最多等待 10 秒 → 仍未退出则 `SIGKILL`。
  - 若配置了 `post_exec`，会在停止后执行（失败只警告，不阻塞整体 stop）。

注意：stop 不会自动停止 `<name>` 的 dependencies（它依赖的那些）。如果你希望“把整条依赖链都停掉”，需要显式对顶层依赖逐个 stop。

### 缺失依赖（deps-missing）

- 当配置中声明的依赖项在当前加载的配置集合中不存在时，该进程会被标记为 `deps-missing`（且不会处于运行态）。
- `wait-for-up` 在遇到 `deps-missing` 会直接返回失败，方便脚本化判断。

### 显式等待（wait-for-up / wait-for-down）

当你需要脚本化/流水线中严格等待状态变化时使用：

```bash
process-vison wait-for-up webapp --timeout 30
process-vison wait-for-down webapp --timeout 30
```

## Docker 使用

```bash
# 运行
docker run -d \
  --name process-vison \
  -v ./config:/etc/process-vison/process.d:ro \
  -v ./logs:/var/log/process-vison \
  -v ./pids:/var/run/process-vison \
  process-vison:latest

# 控制进程
docker exec process-vison process-vison start my-service
docker exec process-vison process-vison status
```

## 项目结构

```
process-vison/
├── src/
│   ├── main.rs              # CLI 入口
│   ├── config/              # 配置管理
│   ├── process/             # 进程管理
│   ├── ipc/                 # 进程间通信
│   ├── logging/             # 日志管理
│   ├── daemon/              # 守护进程
│   └── cli/                 # CLI 工具
└── etc/process-vison/process.d/  # 配置文件目录
```

## 许可证

MIT License
