//! Client settings persisted as JSON in the user's config directory.
//!
//! Set `ICQ_CLONE_HOME` (or pass `--config-dir` to the apps) to use a separate
//! profile, which is handy for running two clients on one machine.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use icq_protocol::{Status, Uin};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ClientConfig {
    pub server: String,
    pub tls: bool,
    pub uin: Option<Uin>,
    pub save_password: bool,
    /// Only stored when `save_password` is set (plain text, like the
    /// original client's "save password" box).
    pub password: Option<String>,
    pub initial_status: Status,
    pub sounds: bool,
    pub download_dir: Option<PathBuf>,
    pub away_message: String,
}

impl Default for ClientConfig {
    fn default() -> Self {
        ClientConfig {
            server: format!("localhost:{}", icq_protocol::DEFAULT_PORT),
            tls: true,
            uin: None,
            save_password: false,
            password: None,
            initial_status: Status::Online,
            sounds: true,
            download_dir: None,
            away_message: "I am away from my computer right now.".into(),
        }
    }
}

/// Directory holding `config.json` and `known_servers.json`.
pub fn default_config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ICQ_CLONE_HOME") {
        return PathBuf::from(dir);
    }
    directories::ProjectDirs::from("org", "icq-clone", "icq-clone")
        .map(|d| d.config_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".icq-clone"))
}

/// Settings together with the directory they were loaded from.
#[derive(Clone, Debug)]
pub struct Profile {
    pub dir: PathBuf,
    pub config: ClientConfig,
}

impl Profile {
    pub fn load(dir: Option<PathBuf>) -> Profile {
        let dir = dir.unwrap_or_else(default_config_dir);
        let config = fs::read_to_string(dir.join("config.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Profile { dir, config }
    }

    pub fn save(&self) -> Result<()> {
        fs::create_dir_all(&self.dir)
            .with_context(|| format!("creating {}", self.dir.display()))?;
        let mut cfg = self.config.clone();
        if !cfg.save_password {
            cfg.password = None;
        }
        let path = self.dir.join("config.json");
        write_private(&path, serde_json::to_string_pretty(&cfg)?.as_bytes())
            .with_context(|| format!("writing {}", path.display()))
    }

    pub fn known_servers_path(&self) -> PathBuf {
        self.dir.join("known_servers.json")
    }

    /// Configured download folder, else `~/Downloads/ICQ Clone`, else a
    /// `received` folder inside the profile.
    pub fn download_dir(&self) -> PathBuf {
        if let Some(d) = &self.config.download_dir {
            return d.clone();
        }
        directories::UserDirs::new()
            .and_then(|d| d.download_dir().map(|p| p.join("ICQ Clone")))
            .unwrap_or_else(|| self.dir.join("received"))
    }

    /// Connection options for the configured server.
    pub fn connect_options(&self, trust_new_certificate: bool) -> crate::ConnectOptions {
        crate::ConnectOptions {
            server: self.config.server.clone(),
            tls: self.config.tls,
            trust_new_certificate,
            download_dir: self.download_dir(),
            known_servers: Some(self.known_servers_path()),
        }
    }
}

#[cfg(unix)]
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(data)
}

#[cfg(not(unix))]
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    fs::write(path, data)
}
