# Multi-stage build for Process-Vison
FROM rust:1.83-slim as builder

WORKDIR /usr/src/process-vison

# 安装依赖
RUN apt-get update && \
    apt-get install -y \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*

# 复制 Cargo 配置
COPY Cargo.toml Cargo.lock* ./

# 创建虚拟源码目录以构建依赖
RUN mkdir src && \
    echo "fn main() {}" > src/main.rs && \
    cargo build --release && \
    rm -rf src

# 复制实际源码
COPY src ./src

# 构建项目
RUN touch src/main.rs && cargo build --release

# 运行时镜像
FROM debian:bookworm-slim

# 安装运行时依赖
RUN apt-get update && \
    apt-get install -y \
    ca-certificates \
    && rm -rf /var/lib/apt/lists/*

# 创建用户
RUN useradd -r -s /bin/false process-vison

# 复制二进制文件
COPY --from=builder /usr/src/process-vison/target/release/process-vison /usr/local/bin/

# 创建必要的目录
RUN mkdir -p /etc/process-vison/process.d \
             /var/run/process-vison \
             /var/log/process-vison \
    && chown -R process-vison:process-vison /var/run/process-vison \
                                  /var/log/process-vison

# 切换用户
USER process-vison

# 暴露配置和日志目录作为卷
VOLUME ["/etc/process-vison/process.d", "/var/log/process-vison"]

# 默认启动daemon
CMD ["process-vison", "daemon"]
