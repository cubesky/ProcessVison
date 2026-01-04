//! Process-Vison 主入口
//!
//! 命令行工具的主函数

use clap::Parser;
use process_vison::cli::commands::Cli;

#[cfg(unix)]
use process_vison::cli::handler::CliHandler;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    #[cfg(not(unix))]
    {
        eprintln!("Error: Process-Vison only supports Unix/Linux systems");
        eprintln!("This tool requires Unix-specific features like process forking, signals, and Unix domain sockets");
        std::process::exit(1);
    }

    #[cfg(unix)]
    {
        // 初始化日志
        tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::from_default_env()
                    .add_directive(tracing::Level::INFO.into())
                    .add_directive("hyper_util=error".parse()?)
                    .add_directive("hyper=error".parse()?)
                    .add_directive("reqwest=error".parse()?)
            )
            .init();

        // 解析命令行参数
        let cli = Cli::parse();

        // 创建命令处理器
        let handler = CliHandler::new();

        // 执行命令
        if let Err(e) = handler.handle(cli.command).await {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }

        Ok(())
    }
}
