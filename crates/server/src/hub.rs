//! In-memory state shared by all connections: who is online, their status,
//! and file transfers being relayed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use anyhow::Result;
use icq_protocol::{ContactEntry, ServerMsg, Status, Uin};
use tokio::sync::{mpsc, Notify};

use crate::db::{self, Db};

#[derive(Clone)]
pub struct SessionHandle {
    pub conn_id: u64,
    pub tx: mpsc::Sender<ServerMsg>,
    pub status: Status,
    pub away_message: Option<String>,
    pub nickname: String,
    /// Notified to force the connection to close (e.g. duplicate login).
    pub kill: Arc<Notify>,
}

#[derive(Clone, Debug)]
pub struct Transfer {
    pub from: Uin,
    pub to: Uin,
    pub size: u64,
    pub relayed: u64,
    pub accepted: bool,
}

pub struct Hub {
    pub db: Db,
    pub server_name: String,
    pub motd: String,
    sessions: RwLock<HashMap<Uin, SessionHandle>>,
    transfers: Mutex<HashMap<u64, Transfer>>,
    next_transfer: AtomicU64,
    next_conn: AtomicU64,
}

impl Hub {
    pub fn new(db: Db, server_name: String, motd: String) -> Hub {
        Hub {
            db,
            server_name,
            motd,
            sessions: RwLock::new(HashMap::new()),
            transfers: Mutex::new(HashMap::new()),
            next_transfer: AtomicU64::new(1),
            next_conn: AtomicU64::new(1),
        }
    }

    pub fn next_conn_id(&self) -> u64 {
        self.next_conn.fetch_add(1, Ordering::Relaxed)
    }

    pub fn session(&self, uin: Uin) -> Option<SessionHandle> {
        self.sessions.read().unwrap().get(&uin).cloned()
    }

    pub fn online_count(&self) -> usize {
        self.sessions.read().unwrap().len()
    }

    /// Installs a session, returning the one it replaced.
    pub fn insert_session(&self, uin: Uin, handle: SessionHandle) -> Option<SessionHandle> {
        self.sessions.write().unwrap().insert(uin, handle)
    }

    /// Removes the session if it still belongs to `conn_id`.
    pub fn remove_session(&self, uin: Uin, conn_id: u64) -> bool {
        let mut sessions = self.sessions.write().unwrap();
        match sessions.get(&uin) {
            Some(s) if s.conn_id == conn_id => {
                sessions.remove(&uin);
                true
            }
            _ => false,
        }
    }

    pub fn update_session(&self, uin: Uin, f: impl FnOnce(&mut SessionHandle)) {
        if let Some(s) = self.sessions.write().unwrap().get_mut(&uin) {
            f(s);
        }
    }

    /// Status and away message as seen by other users.
    pub fn visible_presence(&self, uin: Uin) -> (Status, Option<String>) {
        match self.session(uin) {
            Some(s) => {
                let status = s.status.visible();
                let away = if status.is_away_like() {
                    s.away_message.filter(|m| !m.is_empty())
                } else {
                    None
                };
                (status, away)
            }
            None => (Status::Offline, None),
        }
    }

    /// Sends `msg` to `uin` if they are online. Returns whether it was queued.
    pub async fn send_to(&self, uin: Uin, msg: ServerMsg) -> bool {
        let tx = self.session(uin).map(|s| s.tx);
        match tx {
            Some(tx) => tx.send(msg).await.is_ok(),
            None => false,
        }
    }

    pub fn contact_entry(&self, uin: Uin, nickname: String, authorized: bool) -> ContactEntry {
        let (status, away_message) = if authorized {
            self.visible_presence(uin)
        } else {
            (Status::Offline, None)
        };
        ContactEntry {
            uin,
            nickname,
            authorized,
            status,
            away_message,
        }
    }

    /// Tells every online user that has `uin` (authorized) in their list
    /// about its current visible presence.
    pub async fn broadcast_presence(&self, uin: Uin) -> Result<()> {
        let (status, away_message) = self.visible_presence(uin);
        let watchers = self.db.call(move |c| db::watchers_of(c, uin)).await?;
        for (owner, authorized) in watchers {
            if authorized {
                self.send_to(
                    owner,
                    ServerMsg::Presence {
                        uin,
                        status,
                        away_message: away_message.clone(),
                    },
                )
                .await;
            }
        }
        Ok(())
    }

    pub async fn broadcast_to_watchers(&self, uin: Uin, msg: ServerMsg) -> Result<()> {
        let watchers = self.db.call(move |c| db::watchers_of(c, uin)).await?;
        for (owner, _) in watchers {
            self.send_to(owner, msg.clone()).await;
        }
        Ok(())
    }

    // ---- file transfers -------------------------------------------------

    pub fn new_transfer(&self, from: Uin, to: Uin, size: u64) -> u64 {
        let id = self.next_transfer.fetch_add(1, Ordering::Relaxed);
        self.transfers.lock().unwrap().insert(
            id,
            Transfer {
                from,
                to,
                size,
                relayed: 0,
                accepted: false,
            },
        );
        id
    }

    pub fn transfer(&self, id: u64) -> Option<Transfer> {
        self.transfers.lock().unwrap().get(&id).cloned()
    }

    pub fn update_transfer(&self, id: u64, f: impl FnOnce(&mut Transfer)) {
        if let Some(t) = self.transfers.lock().unwrap().get_mut(&id) {
            f(t);
        }
    }

    pub fn remove_transfer(&self, id: u64) -> Option<Transfer> {
        self.transfers.lock().unwrap().remove(&id)
    }

    /// Removes every transfer involving `uin`, returning (id, other party).
    pub fn drop_transfers_of(&self, uin: Uin) -> Vec<(u64, Uin)> {
        let mut transfers = self.transfers.lock().unwrap();
        let ids: Vec<(u64, Uin)> = transfers
            .iter()
            .filter(|(_, t)| t.from == uin || t.to == uin)
            .map(|(id, t)| (*id, if t.from == uin { t.to } else { t.from }))
            .collect();
        for (id, _) in &ids {
            transfers.remove(id);
        }
        ids
    }
}
