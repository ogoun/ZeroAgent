mod config;
mod server;
#[cfg(test)]
mod tests;

use clap::{Parser, Subcommand};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(version, about = "ZeroAgent relay")]
struct Cli {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Generate a bearer token. Only the digest belongs in the relay config.
    Token,
    /// Validate TOML, TLS certificate chain and matching private key.
    Check {
        #[arg(long)]
        config: PathBuf,
    },
    /// Accept TLS connections until the service is stopped.
    Serve {
        #[arg(long)]
        config: PathBuf,
    },
}

async fn run(action: Action) -> config::Result<()> {
    match action {
        Action::Token => {
            let (token, hash) = config::generate()?;
            println!("token = \"{token}\"\ncurrent_sha256 = \"{hash}\"");
        }
        Action::Check { config } => {
            config::Settings::load(&config).await?;
            println!("ok");
        }
        Action::Serve { config } => {
            let settings = config::Settings::load(&config).await?;
            let listener = tokio::net::TcpListener::bind(settings.listen)
                .await
                .map_err(|_| "не удалось открыть порт")?;
            println!(
                "TLS {}",
                listener.local_addr().map_err(|_| "ошибка адреса")?
            );
            server::serve(listener, settings)
                .await
                .map_err(|_| "ошибка приёма соединения")?;
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse().action).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("zero-agent-relay: {message}");
            ExitCode::FAILURE
        }
    }
}
