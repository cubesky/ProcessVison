# Process-Vison 编译和测试指南

## 发布（GitHub tag → GitHub Release）

本仓库通过 GitHub Actions 在推送 tag 时自动编译并发布 Release（Linux x86_64）。

- 详细说明见 [RELEASING.md](RELEASING.md)

## 在 WSL (Windows Subsystem for Linux) 中编译

### 1. 安装 Rust 工具链

```bash
# 更新包管理器
sudo apt update

# 安装 Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source $HOME/.cargo/env

# 验证安装
rustc --version
cargo --version
```

### 2. 安装系统依赖

```bash
# 安装编译依赖
sudo apt install build-essential pkg-config libssl-dev

# 安装可选依赖（用于某些 readycheck 脚本）
sudo apt install curl redis-tools postgresql-client
```

### 3. 克隆并编译

```bash
# 进入项目目录
cd /mnt/d/Workspace/process-vison

# 检查代码（快速编译检查）
cargo check

# 完整编译（开发版本）
cargo build

# 发布版本编译（优化）
cargo build --release

# 运行测试
cargo test
```

### 4. 运行示例

```bash
# 启动守护进程
./target/debug/process-vison daemon

# 在另一个终端中测试
./target/debug/process-vison list
./target/debug/process-vison status
```

## 配置测试环境

### 创建测试配置目录

```bash
sudo mkdir -p /etc/process-vison/process.d
sudo mkdir -p /var/run/process-vison
sudo mkdir -p /var/log/process-vison
```

### 复制测试配置

```bash
sudo cp etc/process-vison/process.d/*.toml /etc/process-vison/process.d/
```

### 创建简单的测试进程

#### /etc/process-vison/process.d/sleep-service.toml
```toml
name = "sleep-service"
command = "/bin/sleep"
args = ["3600"]
auto_start = false
auto_restart = false
```

### 运行测试

```bash
# 终端 1：启动守护进程
./target/debug/process-vison daemon

# 终端 2：测试命令
./target/debug/process-vison start sleep-service
./target/debug/process-vison status
./target/debug/process-vison signal sleep-service SIGTERM
./target/debug/process-vison stop sleep-service
```

## 功能验证测试

### 1. 基本进程管理

```bash
# 启动进程
./target/debug/process-vison start sleep-service

# 查看状态（应该是 up）
./target/debug/process-vison status sleep-service

# 查看所有进程
./target/debug/process-vison list

# 停止进程
./target/debug/process-vison stop sleep-service

# 查看状态（应该是 down）
./target/debug/process-vison status
```

### 2. 依赖管理测试

创建测试配置：

#### /etc/process-vison/process.d/dep-a.toml
```toml
name = "dep-a"
command = "/bin/sleep"
args = ["3600"]
auto_start = false

[ready_check]
command = "/bin/true"  # 总是成功
```

#### /etc/process-vison/process.d/dep-b.toml
```toml
name = "dep-b"
command = "/bin/sleep"
args = ["3600"]
auto_start = false
depends_on = ["dep-a"]

[ready_check]
command = "/bin/true"
```

测试依赖：
```bash
# 重载配置
./target/debug/process-vison reload

# 启动 dep-b（会自动启动 dep-a）
./target/debug/process-vison start dep-b

# 查看状态（应该看到 dep-a 和 dep-b 都是 up）
./target/debug/process-vison status
```

### 3. 信号发送测试

```bash
# 启动进程
./target/debug/process-vison start sleep-service

# 发送 SIGTERM
./target/debug/process-vison signal sleep-service SIGTERM

# 检查状态（应该看到进程停止）
./target/debug/process-vison status
```

### 4. ReadyCheck 测试

创建带健康检查的配置：

#### /etc/process-vison/process.d/http-server.toml
```toml
name = "http-server"
command = "/usr/bin/python3"
args = ["-m", "http.server", "8080"]
working_dir = "/tmp"
auto_start = false

[ready_check]
command = "/usr/bin/curl -f http://localhost:8080/ || exit 1"
interval_secs = 2
timeout_secs = 10
```

测试：
```bash
# 重载配置
./target/debug/process-vison reload

# 启动（会等待 ready_check 成功）
./target/debug/process-vison start http-server

# 在另一个终端检查状态
watch -n 1 './target/debug/process-vison status'
```

## 调试技巧

### 查看日志

```bash
# 守护进程日志
sudo journalctl -u process-vison -f

# 或者如果配置了日志文件
tail -f /var/log/process-vison/*.log
```

### 设置日志级别

```bash
# 设置为 DEBUG 级别
RUST_LOG=debug ./target/debug/process-vison daemon

# 设置为 TRACE 级别
RUST_LOG=trace ./target/debug/process-vison daemon
```

### 检查配置

```bash
# 验证配置文件语法
cargo run -- config validate /etc/process-vison/process.d/
```

## 常见问题

### 编译错误

**问题**: 找不到 nix crate
```
error: failed to compile: crate `nix` does not exist
```

**解决**: 确保在 Linux 环境中编译（WSL 或真实 Linux）

### 权限错误

**问题**: 无法创建 PID 文件
```
Error: Permission denied (os error 13)
```

**解决**:
```bash
sudo mkdir -p /var/run/process-vison
sudo chown $USER:$USER /var/run/process-vison
```

### Socket 文件错误

**问题**: 无法创建 Unix socket
```
Error: Address already in use
```

**解决**:
```bash
sudo rm -f /var/run/process-vison.sock
```

## 性能测试

### 压力测试

启动多个进程测试性能：

```bash
# 创建 10 个测试进程
for i in {1..10}; do
  cat > /etc/process-vison/process.d/test-$i.toml << EOF
name = "test-$i"
command = "/bin/sleep"
args = ["3600"]
auto_start = true
EOF
done

# 重载配置
./target/debug/process-vison reload

# 查看所有进程
./target/debug/process-vison list
```

### 内存使用

```bash
# 查看进程内存使用
ps aux | grep process-vison

# 使用 pmap 查看详细内存映射
pmap $(pidof process-vison)
```

## 发布到生产

### 1. 编译优化版本

```bash
cargo build --release
```

### 2. 创建发布包

```bash
mkdir -p release
cp target/release/process-vison release/
cp -r etc release/
cp README.md release/
cp FEATURES.md release/

tar czf process-vison-0.1.0.tar.gz release/
```

### 3. 安装到系统

```bash
sudo cp target/release/process-vison /usr/local/bin/
sudo mkdir -p /etc/process-vison/process.d
sudo mkdir -p /var/run/process-vison
sudo mkdir -p /var/log/process-vison
```

### 4. 创建 systemd 服务

```bash
sudo cat > /etc/systemd/system/process-vison.service << 'EOF'
[Unit]
Description=Process-Vison Process Manager
After=network.target

[Service]
Type=forking
ExecStart=/usr/local/bin/process-vison daemon
ExecReload=/usr/local/bin/process-vison reload
ExecStop=/usr/local/bin/process-vison shutdown
Restart=on-failure
RestartSec=5s

[Install]
WantedBy=multi-user.target
EOF

sudo systemctl enable process-vison
sudo systemctl start process-vison
```

## 下一步

- 查看 [FEATURES.md](FEATURES.md) 了解高级功能
- 查看 [README.md](README.md) 了解基本使用
- 查看示例配置文件了解更多配置选项
