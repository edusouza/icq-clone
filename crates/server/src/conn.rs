//! Per-connection protocol handling.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use futures::{SinkExt, StreamExt};
use icq_protocol::*;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, Notify};
use tokio_util::codec::{FramedRead, FramedWrite};

use crate::db::{self, NewUser};
use crate::hub::{Hub, SessionHandle};

/// Connections that send nothing (not even pings) for this long are closed.
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const OUTBOX_CAPACITY: usize = 512;
const MAX_LOGIN_FAILURES: u32 = 5;
const MAX_REGISTRATIONS_PER_CONN: u32 = 3;
const MAX_NICK_LEN: usize = 32;
const MAX_FIELD_LEN: usize = 256;
const MAX_ABOUT_LEN: usize = 2048;
const MAX_AWAY_LEN: usize = 1024;
const SEARCH_LIMIT: usize = 50;

pub fn hash_password(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow!("hashing password: {e}"))?
        .to_string())
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|h| {
            Argon2::default()
                .verify_password(password.as_bytes(), &h)
                .is_ok()
        })
        .unwrap_or(false)
}

async fn hash_blocking(password: String) -> Result<String> {
    tokio::task::spawn_blocking(move || hash_password(&password)).await?
}

async fn verify_blocking(password: String, hash: String) -> Result<bool> {
    Ok(tokio::task::spawn_blocking(move || verify_password(&password, &hash)).await?)
}

enum Flow {
    Continue,
    Close,
}

struct Conn {
    hub: Arc<Hub>,
    tx: mpsc::Sender<ServerMsg>,
    conn_id: u64,
    kill: Arc<Notify>,
    peer: SocketAddr,
    uin: Option<Uin>,
    login_failures: u32,
    registrations: u32,
}

pub async fn handle<S>(hub: Arc<Hub>, stream: S, peer: SocketAddr)
where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let (r, w) = tokio::io::split(stream);
    let mut reader = FramedRead::new(r, ServerCodec::default());
    let mut writer = FramedWrite::new(w, ServerCodec::default());
    let (tx, mut rx) = mpsc::channel::<ServerMsg>(OUTBOX_CAPACITY);

    let writer_task = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            let last = matches!(msg, ServerMsg::Kicked { .. });
            if writer.send(msg).await.is_err() {
                break;
            }
            if last {
                break;
            }
        }
        let _ = writer.close().await;
    });

    let mut conn = Conn {
        conn_id: hub.next_conn_id(),
        hub,
        tx,
        kill: Arc::new(Notify::new()),
        peer,
        uin: None,
        login_failures: 0,
        registrations: 0,
    };
    tracing::debug!(%peer, conn = conn.conn_id, "connected");

    let _ = conn
        .tx
        .send(ServerMsg::Hello {
            server_name: conn.hub.server_name.clone(),
            protocol_version: PROTOCOL_VERSION,
            motd: conn.hub.motd.clone(),
        })
        .await;

    let kill = conn.kill.clone();
    loop {
        tokio::select! {
            _ = kill.notified() => break,
            frame = tokio::time::timeout(IDLE_TIMEOUT, reader.next()) => match frame {
                Err(_) => {
                    tracing::debug!(%peer, "idle timeout");
                    break;
                }
                Ok(None) => break,
                Ok(Some(Err(e))) => {
                    tracing::debug!(%peer, "read error: {e}");
                    break;
                }
                Ok(Some(Ok(msg))) => match conn.dispatch(msg).await {
                    Ok(Flow::Continue) => {}
                    Ok(Flow::Close) => break,
                    Err(e) => {
                        tracing::error!(%peer, "request failed: {e:#}");
                        conn.send(ServerMsg::Error { message: "internal server error".into() }).await;
                    }
                },
            },
        }
    }

    if let Err(e) = conn.cleanup().await {
        tracing::warn!(%peer, "cleanup failed: {e:#}");
    }
    tracing::debug!(%peer, conn = conn.conn_id, "disconnected");
    drop(conn);
    let _ = tokio::time::timeout(Duration::from_secs(5), writer_task).await;
}

fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

fn sanitize_file_name(name: &str) -> String {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>();
    let base = clip(&base, 255);
    if base.is_empty() || base == "." || base == ".." {
        "file".to_string()
    } else {
        base
    }
}

fn validate_nickname(nick: &str) -> Result<String, String> {
    let nick = nick.trim();
    if nick.is_empty() {
        return Err("Nickname cannot be empty".into());
    }
    if nick.chars().count() > MAX_NICK_LEN {
        return Err(format!("Nickname is limited to {MAX_NICK_LEN} characters"));
    }
    if nick.chars().any(char::is_control) {
        return Err("Nickname contains invalid characters".into());
    }
    Ok(nick.to_string())
}

fn validate_password(pw: &str) -> Result<(), String> {
    if pw.chars().count() < 4 {
        return Err("Password must have at least 4 characters".into());
    }
    if pw.len() > 128 {
        return Err("Password is too long".into());
    }
    Ok(())
}

impl Conn {
    async fn send(&self, msg: ServerMsg) {
        let _ = self.tx.send(msg).await;
    }

    async fn error(&self, message: impl Into<String>) -> Result<Flow> {
        self.send(ServerMsg::Error {
            message: message.into(),
        })
        .await;
        Ok(Flow::Continue)
    }

    async fn dispatch(&mut self, msg: ClientMsg) -> Result<Flow> {
        if let ClientMsg::Ping = msg {
            self.send(ServerMsg::Pong).await;
            return Ok(Flow::Continue);
        }
        let Some(me) = self.uin else {
            return match msg {
                ClientMsg::Register {
                    password,
                    nickname,
                    first_name,
                    last_name,
                    email,
                } => {
                    self.register(password, nickname, first_name, last_name, email)
                        .await
                }
                ClientMsg::Login {
                    uin,
                    password,
                    status,
                    protocol_version,
                } => self.login(uin, password, status, protocol_version).await,
                ClientMsg::Logout => Ok(Flow::Close),
                _ => self.error("You must log in first").await,
            };
        };

        match msg {
            ClientMsg::Ping => unreachable!(),
            ClientMsg::Register { .. } | ClientMsg::Login { .. } => {
                self.error("Already logged in").await
            }
            ClientMsg::Logout => Ok(Flow::Close),
            ClientMsg::SetStatus {
                status,
                away_message,
            } => self.set_status(me, status, away_message).await,
            ClientMsg::GetUserInfo { uin } => {
                match self.hub.db.call(move |c| db::get_user(c, uin)).await? {
                    Some(info) => self.send(ServerMsg::UserInfo { info }).await,
                    None => self.send(ServerMsg::Error {
                        message: format!("UIN {uin} does not exist"),
                    })
                    .await,
                }
                Ok(Flow::Continue)
            }
            ClientMsg::UpdateProfile { profile } => self.update_profile(me, profile).await,
            ClientMsg::ChangePassword {
                old_password,
                new_password,
            } => self.change_password(me, old_password, new_password).await,
            ClientMsg::Search { query } => self.search(query).await,
            ClientMsg::AddContact {
                uin,
                request_message,
            } => self.add_contact(me, uin, request_message).await,
            ClientMsg::RemoveContact { uin } => {
                self.hub
                    .db
                    .call(move |c| db::remove_contact(c, me, uin))
                    .await?;
                self.send(ServerMsg::ContactRemoved { uin }).await;
                Ok(Flow::Continue)
            }
            ClientMsg::AuthRespond {
                uin,
                grant,
                message,
            } => self.auth_respond(me, uin, grant, message).await,
            ClientMsg::SendMessage { to, text, local_id } => {
                self.send_message(me, to, text, local_id).await
            }
            ClientMsg::Typing { to, typing } => {
                if to != me {
                    self.hub
                        .send_to(to, ServerMsg::Typing { from: me, typing })
                        .await;
                }
                Ok(Flow::Continue)
            }
            ClientMsg::GetHistory {
                with,
                before_id,
                limit,
            } => {
                let (messages, has_more) = self
                    .hub
                    .db
                    .call(move |c| db::history(c, me, with, before_id, limit))
                    .await?;
                self.send(ServerMsg::History {
                    with,
                    messages,
                    has_more,
                })
                .await;
                Ok(Flow::Continue)
            }
            ClientMsg::FileOffer {
                to,
                file_name,
                size,
                token,
            } => self.file_offer(me, to, file_name, size, token).await,
            ClientMsg::FileRespond {
                transfer_id,
                accept,
            } => self.file_respond(me, transfer_id, accept).await,
            ClientMsg::FileChunk {
                transfer_id,
                offset,
                data,
            } => self.file_chunk(me, transfer_id, offset, data).await,
            ClientMsg::FileDone { transfer_id } => self.file_done(me, transfer_id).await,
            ClientMsg::FileCancel { transfer_id } => {
                if let Some(t) = self.hub.transfer(transfer_id) {
                    if t.from == me || t.to == me {
                        self.hub.remove_transfer(transfer_id);
                        let other = if t.from == me { t.to } else { t.from };
                        self.hub
                            .send_to(
                                other,
                                ServerMsg::FileCancelled {
                                    transfer_id,
                                    reason: "Cancelled by the other side".into(),
                                },
                            )
                            .await;
                    }
                }
                Ok(Flow::Continue)
            }
        }
    }

    async fn register(
        &mut self,
        password: String,
        nickname: String,
        first_name: String,
        last_name: String,
        email: String,
    ) -> Result<Flow> {
        if self.registrations >= MAX_REGISTRATIONS_PER_CONN {
            self.send(ServerMsg::RegisterFailed {
                reason: "Too many registrations from this connection".into(),
            })
            .await;
            return Ok(Flow::Continue);
        }
        let nickname = match validate_nickname(&nickname) {
            Ok(n) => n,
            Err(reason) => {
                self.send(ServerMsg::RegisterFailed { reason }).await;
                return Ok(Flow::Continue);
            }
        };
        if let Err(reason) = validate_password(&password) {
            self.send(ServerMsg::RegisterFailed { reason }).await;
            return Ok(Flow::Continue);
        }
        let password_hash = hash_blocking(password).await?;
        let user = NewUser {
            password_hash,
            nickname,
            first_name: clip(&first_name, MAX_FIELD_LEN),
            last_name: clip(&last_name, MAX_FIELD_LEN),
            email: clip(&email, MAX_FIELD_LEN),
        };
        let uin = self.hub.db.call(move |c| db::create_user(c, user)).await?;
        self.registrations += 1;
        tracing::info!(peer = %self.peer, uin, "registered new account");
        self.send(ServerMsg::Registered { uin }).await;
        Ok(Flow::Continue)
    }

    async fn login(
        &mut self,
        uin: Uin,
        password: String,
        status: Status,
        protocol_version: u32,
    ) -> Result<Flow> {
        if protocol_version != PROTOCOL_VERSION {
            self.send(ServerMsg::LoginFailed {
                reason: format!(
                    "Protocol version mismatch (server {PROTOCOL_VERSION}, client {protocol_version})"
                ),
            })
            .await;
            return Ok(Flow::Continue);
        }
        let hash = self.hub.db.call(move |c| db::password_hash(c, uin)).await?;
        let ok = match hash {
            Some(hash) => verify_blocking(password, hash).await?,
            None => false,
        };
        if !ok {
            self.login_failures += 1;
            tokio::time::sleep(Duration::from_millis(750)).await;
            self.send(ServerMsg::LoginFailed {
                reason: "Wrong UIN or password".into(),
            })
            .await;
            return Ok(if self.login_failures >= MAX_LOGIN_FAILURES {
                Flow::Close
            } else {
                Flow::Continue
            });
        }

        let info = self
            .hub
            .db
            .call(move |c| db::get_user(c, uin))
            .await?
            .ok_or_else(|| anyhow!("user vanished"))?;
        let status = if status == Status::Offline {
            Status::Online
        } else {
            status
        };

        let handle = SessionHandle {
            conn_id: self.conn_id,
            tx: self.tx.clone(),
            status,
            away_message: None,
            nickname: info.nickname.clone(),
            kill: self.kill.clone(),
        };
        if let Some(old) = self.hub.insert_session(uin, handle) {
            let _ = old.tx.try_send(ServerMsg::Kicked {
                reason: "Your UIN was used to log in from another location".into(),
            });
            old.kill.notify_one();
            for (transfer_id, other) in self.hub.drop_transfers_of(uin) {
                self.hub
                    .send_to(
                        other,
                        ServerMsg::FileCancelled {
                            transfer_id,
                            reason: "The other side reconnected".into(),
                        },
                    )
                    .await;
            }
        }
        self.uin = Some(uin);
        tracing::info!(peer = %self.peer, uin, "logged in ({} online)", self.hub.online_count());

        let rows = self.hub.db.call(move |c| db::contacts_of(c, uin)).await?;
        let contacts = rows
            .into_iter()
            .map(|(c, nick, auth)| self.hub.contact_entry(c, nick, auth))
            .collect();
        self.send(ServerMsg::LoginOk {
            info,
            status,
            contacts,
        })
        .await;

        let pending = self
            .hub
            .db
            .call(move |c| db::take_undelivered(c, uin))
            .await?;
        for (message, from_nickname) in pending {
            self.send(ServerMsg::Message {
                message,
                from_nickname,
                offline: true,
            })
            .await;
        }
        let requests = self
            .hub
            .db
            .call(move |c| db::pending_auth_for(c, uin))
            .await?;
        for (from, message) in requests {
            self.send(ServerMsg::AuthRequest { from, message }).await;
        }

        self.hub.broadcast_presence(uin).await?;
        self.hub.db.call(move |c| db::set_last_seen(c, uin)).await?;
        Ok(Flow::Continue)
    }

    async fn cleanup(&mut self) -> Result<()> {
        let Some(uin) = self.uin.take() else {
            return Ok(());
        };
        if !self.hub.remove_session(uin, self.conn_id) {
            // Replaced by a newer login; that session owns presence now.
            return Ok(());
        }
        for (transfer_id, other) in self.hub.drop_transfers_of(uin) {
            self.hub
                .send_to(
                    other,
                    ServerMsg::FileCancelled {
                        transfer_id,
                        reason: "The other side went offline".into(),
                    },
                )
                .await;
        }
        self.hub.broadcast_presence(uin).await?;
        self.hub.db.call(move |c| db::set_last_seen(c, uin)).await?;
        tracing::info!(peer = %self.peer, uin, "logged out");
        Ok(())
    }

    async fn set_status(
        &mut self,
        me: Uin,
        status: Status,
        away_message: Option<String>,
    ) -> Result<Flow> {
        if status == Status::Offline {
            return self
                .error("To go offline, disconnect from the server")
                .await;
        }
        let away = away_message
            .map(|m| clip(&m, MAX_AWAY_LEN))
            .filter(|m| !m.is_empty());
        self.hub.update_session(me, |s| {
            s.status = status;
            s.away_message = away;
        });
        self.hub.broadcast_presence(me).await?;
        Ok(Flow::Continue)
    }

    async fn update_profile(&mut self, me: Uin, mut profile: ProfileUpdate) -> Result<Flow> {
        profile.nickname = match validate_nickname(&profile.nickname) {
            Ok(n) => n,
            Err(e) => return self.error(e).await,
        };
        for field in [
            &mut profile.first_name,
            &mut profile.last_name,
            &mut profile.email,
            &mut profile.city,
            &mut profile.country,
        ] {
            *field = clip(field, MAX_FIELD_LEN);
        }
        profile.about = clip(&profile.about, MAX_ABOUT_LEN);

        let old_nick = self.hub.session(me).map(|s| s.nickname).unwrap_or_default();
        let p = profile.clone();
        let info = self
            .hub
            .db
            .call(move |c| {
                db::update_profile(c, me, &p)?;
                db::get_user(c, me)
            })
            .await?
            .ok_or_else(|| anyhow!("user vanished"))?;
        self.hub
            .update_session(me, |s| s.nickname = info.nickname.clone());
        self.send(ServerMsg::ProfileUpdated { info: info.clone() })
            .await;
        if old_nick != info.nickname {
            self.hub
                .broadcast_to_watchers(
                    me,
                    ServerMsg::NicknameChanged {
                        uin: me,
                        nickname: info.nickname,
                    },
                )
                .await?;
        }
        Ok(Flow::Continue)
    }

    async fn change_password(&mut self, me: Uin, old: String, new: String) -> Result<Flow> {
        if let Err(e) = validate_password(&new) {
            return self.error(e).await;
        }
        let hash = self
            .hub
            .db
            .call(move |c| db::password_hash(c, me))
            .await?
            .unwrap_or_default();
        if !verify_blocking(old, hash).await? {
            return self.error("Current password is wrong").await;
        }
        let new_hash = hash_blocking(new).await?;
        self.hub
            .db
            .call(move |c| db::set_password_hash(c, me, &new_hash))
            .await?;
        self.send(ServerMsg::PasswordChanged).await;
        Ok(Flow::Continue)
    }

    async fn search(&mut self, query: SearchQuery) -> Result<Flow> {
        let text_empty = query.text.as_deref().map_or(true, |t| t.trim().is_empty());
        if query.uin.is_none() && text_empty && !query.online_only {
            return self.error("Enter a UIN, nickname, name or e-mail to search").await;
        }
        let q = query.clone();
        let limit = if query.online_only { 1000 } else { SEARCH_LIMIT };
        let users = self
            .hub
            .db
            .call(move |c| db::search(c, &q, limit))
            .await?;
        let results: Vec<SearchResult> = users
            .into_iter()
            .map(|u| SearchResult {
                online: self.hub.visible_presence(u.uin).0.is_online(),
                uin: u.uin,
                nickname: u.nickname,
                first_name: u.first_name,
                last_name: u.last_name,
                email: u.email,
                require_auth: u.require_auth,
            })
            .filter(|r| !query.online_only || r.online)
            .take(SEARCH_LIMIT)
            .collect();
        self.send(ServerMsg::SearchResults { results }).await;
        Ok(Flow::Continue)
    }

    async fn add_contact(&mut self, me: Uin, uin: Uin, request_message: String) -> Result<Flow> {
        if uin == me {
            return self.error("You cannot add yourself").await;
        }
        let Some(target) = self.hub.db.call(move |c| db::get_user(c, uin)).await? else {
            return self.error(format!("UIN {uin} does not exist")).await;
        };
        let request_message = clip(&request_message, MAX_AWAY_LEN);
        let require_auth = target.require_auth;
        let req = request_message.clone();
        let authorized = self
            .hub
            .db
            .call(move |c| {
                let already = db::contact_row(c, me, uin)?.unwrap_or(false);
                let authorized = already || !require_auth;
                db::upsert_contact(c, me, uin, authorized)?;
                if !authorized {
                    db::add_auth_request(c, me, uin, &req)?;
                }
                Ok(authorized)
            })
            .await?;

        let contact = self
            .hub
            .contact_entry(uin, target.nickname.clone(), authorized);
        self.send(ServerMsg::ContactAdded { contact }).await;

        let my_summary = self
            .hub
            .db
            .call(move |c| db::summary(c, me))
            .await?
            .ok_or_else(|| anyhow!("user vanished"))?;
        if authorized {
            self.hub
                .send_to(uin, ServerMsg::YouWereAdded { by: my_summary })
                .await;
        } else {
            self.hub
                .send_to(
                    uin,
                    ServerMsg::AuthRequest {
                        from: my_summary,
                        message: request_message,
                    },
                )
                .await;
        }
        Ok(Flow::Continue)
    }

    async fn auth_respond(
        &mut self,
        me: Uin,
        requester: Uin,
        grant: bool,
        message: String,
    ) -> Result<Flow> {
        let existed = self
            .hub
            .db
            .call(move |c| {
                let existed = db::take_auth_request(c, requester, me)?;
                if existed && grant {
                    db::set_authorized(c, requester, me)?;
                }
                Ok(existed)
            })
            .await?;
        if !existed {
            return self
                .error(format!("No pending authorization request from {requester}"))
                .await;
        }
        let me_summary = self
            .hub
            .db
            .call(move |c| db::summary(c, me))
            .await?
            .ok_or_else(|| anyhow!("user vanished"))?;
        self.hub
            .send_to(
                requester,
                ServerMsg::AuthReply {
                    from: me_summary.clone(),
                    granted: grant,
                    message: clip(&message, MAX_AWAY_LEN),
                },
            )
            .await;
        if grant {
            let contact = self.hub.contact_entry(me, me_summary.nickname, true);
            self.hub
                .send_to(requester, ServerMsg::ContactUpdated { contact })
                .await;
        }
        Ok(Flow::Continue)
    }

    async fn send_message(&mut self, me: Uin, to: Uin, text: String, local_id: u64) -> Result<Flow> {
        if to == me {
            return self.error("You cannot message yourself").await;
        }
        let text = text.trim_end().to_string();
        if text.trim().is_empty() {
            return self.error("Message is empty").await;
        }
        if text.len() > MAX_MESSAGE_LEN {
            return self
                .error(format!("Message is longer than {MAX_MESSAGE_LEN} bytes"))
                .await;
        }
        let recipient = self.hub.session(to);
        let online = recipient.is_some();
        let stored = self
            .hub
            .db
            .call(move |c| {
                if db::summary(c, to)?.is_none() {
                    return Ok(None);
                }
                let nick = db::summary(c, me)?.map(|s| s.nickname).unwrap_or_default();
                Ok(Some((db::store_message(c, me, to, &text, online)?, nick)))
            })
            .await?;
        let Some((message, from_nickname)) = stored else {
            return self.error(format!("UIN {to} does not exist")).await;
        };

        if let Some(r) = &recipient {
            let _ = r
                .tx
                .send(ServerMsg::Message {
                    message: message.clone(),
                    from_nickname,
                    offline: false,
                })
                .await;
        }
        self.send(ServerMsg::MessageSent {
            local_id,
            message,
            queued: !online,
        })
        .await;

        let (status, away) = self.hub.visible_presence(to);
        if let Some(text) = away {
            self.send(ServerMsg::AutoReply {
                from: to,
                status,
                text,
            })
            .await;
        }
        Ok(Flow::Continue)
    }

    async fn file_offer(
        &mut self,
        me: Uin,
        to: Uin,
        file_name: String,
        size: u64,
        token: u64,
    ) -> Result<Flow> {
        if to == me {
            return self.error("You cannot send files to yourself").await;
        }
        if size > MAX_FILE_SIZE {
            return self
                .error(format!(
                    "File too large (limit {} MB)",
                    MAX_FILE_SIZE / 1024 / 1024
                ))
                .await;
        }
        if self.hub.session(to).is_none() {
            return self
                .error("File transfers need the recipient to be online")
                .await;
        }
        let file_name = sanitize_file_name(&file_name);
        let from = self
            .hub
            .db
            .call(move |c| db::summary(c, me))
            .await?
            .ok_or_else(|| anyhow!("user vanished"))?;
        let transfer_id = self.hub.new_transfer(me, to, size);
        self.send(ServerMsg::FileOfferSent { token, transfer_id })
            .await;
        let delivered = self
            .hub
            .send_to(
                to,
                ServerMsg::FileOffer {
                    transfer_id,
                    from,
                    file_name,
                    size,
                },
            )
            .await;
        if !delivered {
            self.hub.remove_transfer(transfer_id);
            self.send(ServerMsg::FileCancelled {
                transfer_id,
                reason: "Recipient went offline".into(),
            })
            .await;
        }
        Ok(Flow::Continue)
    }

    async fn file_respond(&mut self, me: Uin, transfer_id: u64, accept: bool) -> Result<Flow> {
        let Some(t) = self.hub.transfer(transfer_id) else {
            return self.error("Unknown file transfer").await;
        };
        if t.to != me || t.accepted {
            return self.error("Unknown file transfer").await;
        }
        if accept {
            self.hub.update_transfer(transfer_id, |t| t.accepted = true);
        } else {
            self.hub.remove_transfer(transfer_id);
        }
        let delivered = self
            .hub
            .send_to(
                t.from,
                ServerMsg::FileResponse {
                    transfer_id,
                    accepted: accept,
                },
            )
            .await;
        if accept && !delivered {
            self.hub.remove_transfer(transfer_id);
            self.send(ServerMsg::FileCancelled {
                transfer_id,
                reason: "Sender went offline".into(),
            })
            .await;
        }
        Ok(Flow::Continue)
    }

    async fn file_chunk(
        &mut self,
        me: Uin,
        transfer_id: u64,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Flow> {
        let Some(t) = self.hub.transfer(transfer_id) else {
            // Probably cancelled while chunks were in flight; ignore quietly.
            return Ok(Flow::Continue);
        };
        if t.from != me || !t.accepted {
            return self.error("Transfer not accepted").await;
        }
        let len = data.len() as u64;
        if offset != t.relayed || t.relayed + len > t.size {
            self.hub.remove_transfer(transfer_id);
            let reason = "Transfer protocol error".to_string();
            self.send(ServerMsg::FileCancelled {
                transfer_id,
                reason: reason.clone(),
            })
            .await;
            self.hub
                .send_to(t.to, ServerMsg::FileCancelled { transfer_id, reason })
                .await;
            return Ok(Flow::Continue);
        }
        self.hub
            .update_transfer(transfer_id, |t| t.relayed += len);
        let delivered = self
            .hub
            .send_to(
                t.to,
                ServerMsg::FileChunk {
                    transfer_id,
                    offset,
                    data,
                },
            )
            .await;
        if !delivered {
            self.hub.remove_transfer(transfer_id);
            self.send(ServerMsg::FileCancelled {
                transfer_id,
                reason: "Recipient went offline".into(),
            })
            .await;
        }
        Ok(Flow::Continue)
    }

    async fn file_done(&mut self, me: Uin, transfer_id: u64) -> Result<Flow> {
        let Some(t) = self.hub.transfer(transfer_id) else {
            return Ok(Flow::Continue);
        };
        if t.from != me {
            return self.error("Unknown file transfer").await;
        }
        self.hub.remove_transfer(transfer_id);
        if t.relayed != t.size {
            let reason = "Transfer ended early".to_string();
            self.hub
                .send_to(t.to, ServerMsg::FileCancelled { transfer_id, reason })
                .await;
            return Ok(Flow::Continue);
        }
        self.hub
            .send_to(t.to, ServerMsg::FileDone { transfer_id })
            .await;
        Ok(Flow::Continue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_are_sanitized() {
        assert_eq!(sanitize_file_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_file_name("C:\\Users\\x\\photo.jpg"), "photo.jpg");
        assert_eq!(sanitize_file_name(".."), "file");
        assert_eq!(sanitize_file_name(""), "file");
    }

    #[test]
    fn password_hash_roundtrip() {
        let h = hash_password("secret").unwrap();
        assert!(verify_password("secret", &h));
        assert!(!verify_password("wrong", &h));
    }
}
