//! The `statlock` binary: the web server, the ingestion worker and database upkeep.

mod db_cmd;
mod healthcheck;
mod ingest_cmd;
mod signals;
mod stats_cmd;

use std::io::IsTerminal;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use tracker::config::Config;
use tracker::time::SystemClock;

use healthcheck::Service;
use ingest_cmd::IngestArgs;
use stats_cmd::StatsArgs;

/// Any failure a command can end with; `main` prints it and exits with 1.
type CliResult = Result<(), Box<dyn std::error::Error>>;

/// Deadlock match statistics: web server and ingestion worker.
#[derive(Parser)]
#[command(name = "statlock", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the API and the built website
    Serve {
        /// Address to listen on; 0.0.0.0 accepts connections from other machines
        #[arg(long, default_value = "127.0.0.1")]
        host: IpAddr,
        #[arg(long, default_value_t = 8000)]
        port: u16,
    },
    /// Create a database, or bring it to the newest schema
    Migrate { db: PathBuf },
    /// Reload heroes, items and abilities from the assets API
    RefreshAssets { db: PathBuf },
    /// Fetch match data, and manage what is fetched
    Ingest(IngestArgs),
    /// Print a statistics report, with the numbers the website shows
    Stats(StatsArgs),
    /// Rewrite a database file without its unused space (stop the server and worker first)
    Vacuum { db: PathBuf },
    /// Run SQLite's integrity check on a database file, for example a restored backup
    CheckDb { db: PathBuf },
    /// Exit with 0 if a service is healthy, for the container healthchecks
    #[command(hide = true)]
    Healthcheck {
        #[arg(value_enum)]
        service: Service,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_max_level(tracing::Level::INFO)
        .with_target(false)
        .init();
    match run(cli.command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("statlock: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> CliResult {
    let config = Config::from_env();
    let out = &mut std::io::stdout();
    match command {
        Command::Serve { host, port } => serve(config, SocketAddr::new(host, port)),
        Command::Migrate { db } => db_cmd::migrate(out, &db),
        Command::RefreshAssets { db } => db_cmd::refresh_assets(out, &db, &config),
        Command::Ingest(args) => ingest_cmd::run(out, args, &config, &SystemClock),
        Command::Stats(args) => stats_cmd::run(out, args, &config, &SystemClock),
        Command::Vacuum { db } => db_cmd::vacuum(out, &db),
        Command::CheckDb { db } => db_cmd::check(out, &db),
        Command::Healthcheck { service } => healthcheck::run(service, &config),
    }
}

fn serve(config: Config, addr: SocketAddr) -> CliResult {
    db_cmd::require_current_schema(&config.db_path)?;
    tokio::runtime::Runtime::new()?.block_on(api::app::serve(config, addr))?;
    Ok(())
}
