# Process-Vison 新增功能说明

## 1. 进程依赖管理

### 功能描述
进程可以声明对其他进程的依赖。当启动一个进程时：
- 如果其依赖尚未运行，会自动启动依赖进程
- 等待依赖进程完成启动（通过 ReadyCheck 检查）
- 依赖就绪后，才启动当前进程
- 支持传递依赖（A 依赖 B，B 依赖 C）

### 配置示例
```toml
# webapp 依赖 database 和 redis
name = "webapp"
command = "/usr/bin/webapp"
depends_on = ["database", "redis"]
```

### 启动顺序
自动计算依赖拓扑排序，确保正确的启动顺序：
```
database -> redis -> webapp
```

## 2. ReadyCheck 健康检查

### 功能描述
通过外部脚本检查进程是否真正就绪（可以接受连接）：
- 进程启动后，定期执行检查脚本
- 默认每 5 秒检查一次
- 默认超时 60 秒
- 检查脚本返回退出码 0 表示就绪，非 0 表示未就绪
- 只有就绪后，依赖此进程的其他进程才会启动

### 配置示例
```toml
[ready_check]
command = "/usr/bin/curl -f http://localhost:8080/health || exit 1"
interval_secs = 5   # 检查间隔（默认5秒）
timeout_secs = 60   # 超时时间（默认60秒）
```

### 常见检查脚本
```bash
# HTTP 健康检查
/usr/bin/curl -f http://localhost:8080/health || exit 1

# PostgreSQL 就绪检查
/usr/bin/pg_isready -h localhost

# Redis 就绪检查
/usr/bin/redis-cli ping

# TCP 端口检查
/usr/bin/bash -c '</dev/tcp/localhost/6379' || exit 1
```

## 3. 增强的进程状态

### 新的状态系统
进程现在有以下状态：

| 状态 | 说明 |
|------|------|
| **down** | 进程已停止 |
| **prepare** | 进程正在准备启动 |
| **up** | 进程运行中且就绪 |
| **shutting** | 进程正在停止 |
| **backoff** | 进程崩溃后等待指数避让 |
| **wait-deps** | 等待依赖进程启动和就绪 |

### 状态转换
```
down -> prepare -> (wait-deps) -> up -> shutting -> down
  ^                                                 |
  |----------------------- backoff -----------------|
```

## 4. 信号发送功能

### 功能描述
通过 CLI 向运行中的进程发送 Unix 信号，支持：
- 信号名称：SIGTERM, SIGHUP, SIGUSR1, SIGUSR2 等
- 信号编号：1, 2, 9, 15 等

### 使用示例
```bash
# 发送 SIGTERM (优雅停止)
process-vison signal my-service SIGTERM

# 发送 SIGHUP (重新加载配置)
process-vison signal my-service SIGHUP

# 发送 SIGUSR1 (自定义信号)
process-vison signal my-service SIGUSR1

# 使用信号编号
process-vison signal my-service 15
```

### 常见信号用途
- **SIGTERM (15)**: 优雅停止进程
- **SIGHUP (1)**: 重新加载配置
- **SIGUSR1/SIGUSR2**: 自定义用途
- **SIGKILL (9)**: 强制杀死进程（慎用）

## 5. 完整使用示例

### 场景：Web 应用依赖数据库和缓存

#### database.toml
```toml
name = "database"
command = "/usr/bin/postgres"
args = ["-D", "/var/lib/postgresql/data"]
auto_start = false
auto_restart = true

[ready_check]
command = "/usr/bin/pg_isready -h localhost"
```

#### redis.toml
```toml
name = "redis"
command = "/usr/bin/redis-server"
auto_start = false
auto_restart = true

[ready_check]
command = "/usr/bin/redis-cli ping"
```

#### webapp.toml
```toml
name = "webapp"
command = "/usr/bin/python3"
args = ["-m", "gunicorn", "app:app", "--bind", "0.0.0.0:8000"]
depends_on = ["database", "redis"]
auto_start = true
auto_restart = true

[ready_check]
command = "/usr/bin/curl -f http://localhost:8000/health || exit 1"

environment = [
    "DATABASE_URL=postgresql://localhost/mydb",
    "REDIS_URL=redis://localhost/0",
]
```

### 启动流程
1. 执行 `process-vison start webapp`
2. Process-Vison 检测到 webapp 依赖 database 和 redis
3. 自动启动 database（状态: down -> prepare -> up）
4. 执行 database 的 ready_check，等待就绪
5. database 就绪后，启动 redis
6. 执行 redis 的 ready_check，等待就绪
7. redis 就绪后，启动 webapp
8. 执行 webapp 的 ready_check
9. webapp 就绪，完成启动

### 查看状态
```bash
$ process-vison status
Name      PID     State      Uptime    Restarts
database  1234    up         1h 23m    0
redis     5678    up         1h 22m    0
webapp    9012    up         1h 21m    0
```

### 发送信号
```bash
# 让 webapp 重新加载配置
process-vison signal webapp SIGHUP
```

## 6. 依赖解析特性

### 自动特性
- **循环依赖检测**: 自动检测并拒绝循环依赖配置
- **传递依赖处理**: 自动解析传递依赖关系
- **拓扑排序**: 自动计算正确的启动顺序
- **依赖检查**: 启动前检查所有依赖是否存在

### 依赖关系可视化
```
webapp
├── database
└── redis

api-server
├── database
├── redis
└── webapp
```

## 7. 配置验证

### 启动前验证
Process-Vison 会在加载配置时验证：
- 依赖的进程是否存在
- 是否存在循环依赖
- ReadyCheck 命令是否有效

### 错误示例
```toml
# 错误：循环依赖
# A depends on B, B depends on A
```

输出：
```
Error: Circular dependency detected: A -> B -> A
```

## 8. 最佳实践

### ReadyCheck 建议
1. **快速失败**: 检查脚本应该快速执行（< 5秒）
2. **幂等性**: 检查脚本可以重复执行
3. **明确失败**: 返回非零退出码明确表示未就绪
4. **合理超时**: 根据进程启动时间设置合理的 timeout_secs

### 依赖管理建议
1. **最小依赖**: 只声明必要的依赖
2. **避免深层嵌套**: 不要创建太深的依赖链
3. **考虑故障**: 依赖进程失败时的处理策略
4. **文档化**: 在配置文件中注释说明依赖关系

### 信号使用建议
1. **优雅停止**: 优先使用 SIGTERM 而非 SIGKILL
2. **配置重载**: 使用 SIGHUP 实现配置热重载
3. **自定义信号**: 利用 SIGUSR1/SIGUSR2 实现自定义功能
4. **日志记录**: 进程应该记录接收到的信号
