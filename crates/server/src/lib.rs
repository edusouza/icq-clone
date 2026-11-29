//! ICQ clone server library. The binary in `main.rs` is a thin CLI wrapper;
//! tests start servers through [`Server::bind`].

pub mod conn;
pub mod db;
pub mod hub;
pub mod tls;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use crate::db::Db;
use crate::hub::Hub;

pub struct ServerConfig {
    pub listen: SocketAddr,
    pub db: Db,
    /// `None` serves plain TCP.
    pub tls: Option<Arc<rustls::ServerConfig>>,
    pub server_name: String,
    pub motd: String,
}

pub struct Server {
    listener: TcpListener,
    hub: Arc<Hub>,
    tls: Option<TlsAcceptor>,
}

impl Server {
    pub async fn bind(config: ServerConfig) -> Result<Server> {
        let listener = TcpListener::bind(config.listen).await?;
        Ok(Server {
            listener,
            hub: Arc::new(Hub::new(config.db, config.server_name, config.motd)),
            tls: config.tls.map(TlsAcceptor::from),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.listener.local_addr().expect("bound listener has an address")
    }

    pub fn hub(&self) -> Arc<Hub> {
        self.hub.clone()
    }

    /// Accepts connections forever.
    pub async fn run(self) -> Result<()> {
        loop {
            let (stream, peer) = match self.listener.accept().await {
                Ok(x) => x,
                Err(e) => {
                    tracing::warn!("accept failed: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            let _ = stream.set_nodelay(true);
            let hub = self.hub.clone();
            match self.tls.clone() {
                Some(acceptor) => {
                    tokio::spawn(async move {
                        match tokio::time::timeout(Duration::from_secs(15), acceptor.accept(stream))
                            .await
                        {
                            Ok(Ok(tls)) => conn::handle(hub, tls, peer).await,
                            Ok(Err(e)) => tracing::debug!(%peer, "TLS handshake failed: {e}"),
                            Err(_) => tracing::debug!(%peer, "TLS handshake timed out"),
                        }
                    });
                }
                None => {
                    tokio::spawn(conn::handle(hub, stream, peer));
                }
            }
        }
    }
}
