use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Parser;
use icq_server::db::Db;
use icq_server::{tls, Server, ServerConfig};
use tracing_subscriber::EnvFilter;

/// ICQ clone server.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Args {
    /// Address to listen on.
    #[arg(long, default_value = "0.0.0.0:5190")]
    listen: SocketAddr,
    /// Directory holding the database and generated certificates.
    #[arg(long, default_value = "server-data")]
    data_dir: PathBuf,
    /// SQLite database file (default: <data-dir>/icq.db).
    #[arg(long)]
    db: Option<PathBuf>,
    /// PEM certificate chain (default: <data-dir>/cert.pem, generated if missing).
    #[arg(long)]
    cert: Option<PathBuf>,
    /// PEM private key (default: <data-dir>/key.pem, generated if missing).
    #[arg(long)]
    key: Option<PathBuf>,
    /// Extra host names/IPs to put in a generated self-signed certificate.
    #[arg(long = "hostname")]
    hostnames: Vec<String>,
    /// Serve unencrypted TCP instead of TLS.
    #[arg(long)]
    no_tls: bool,
    /// Name announced to clients.
    #[arg(long, default_value = "ICQ Clone Server")]
    name: String,
    /// Message of the day shown to clients after connecting.
    #[arg(long, default_value = "Welcome! Your UIN is your identity here.")]
    motd: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let args = Args::parse();

    std::fs::create_dir_all(&args.data_dir)
        .with_context(|| format!("creating {}", args.data_dir.display()))?;
    let db_path = args.db.unwrap_or_else(|| args.data_dir.join("icq.db"));
    let db = Db::open(&db_path)?;
    tracing::info!("database: {}", db_path.display());

    let tls = if args.no_tls {
        tracing::warn!("TLS disabled: passwords and messages travel in clear text");
        None
    } else {
        let cert = args.cert.unwrap_or_else(|| args.data_dir.join("cert.pem"));
        let key = args.key.unwrap_or_else(|| args.data_dir.join("key.pem"));
        let setup = tls::load_or_generate(&cert, &key, &args.hostnames)?;
        tracing::info!("TLS certificate: {}", setup.cert_path.display());
        tracing::info!("certificate SHA-256 fingerprint: {}", setup.fingerprint);
        Some(setup.config)
    };

    let server = Server::bind(ServerConfig {
        listen: args.listen,
        db,
        tls,
        server_name: args.name,
        motd: args.motd,
    })
    .await?;
    tracing::info!("listening on {}", server.local_addr());

    tokio::select! {
        r = server.run() => r,
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("shutting down");
            Ok(())
        }
    }
}
