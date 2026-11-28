use clap::Parser;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = dotenvy::dotenv();
    let cli = cateye::cli::Cli::parse();
    // The TUI owns the terminal, so log to stderr only for other subcommands.
    if !matches!(cli.command, cateye::cli::Command::Tui(_)) {
        tracing_subscriber::fmt()
            .with_env_filter(
                EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
            )
            .with_writer(std::io::stderr)
            .init();
    }
    cateye::cli::run(cli).await
}
