//! Client-side state shared by both frontends.
//!
//! Feed every [`ClientEvent`] into [`Model::apply`]; it updates contacts,
//! conversations, transfers and notices, and returns [`Signal`]s the UI may
//! react to (play a sound, pop up a window...). Helper methods build the
//! [`ClientMsg`]s for common actions while keeping local state consistent.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use icq_protocol::{
    ChatMessage, ClientMsg, ContactEntry, SearchResult, ServerMsg, Status, Timestamp, Uin,
    UserInfo, UserSummary,
};

use crate::net::{ClientEvent, TransferEvent};
use crate::sound::SoundKind;
use crate::tls::TlsInfo;

const HISTORY_PAGE: u32 = 50;
/// How long a "typing" notification stays valid without refresh.
const TYPING_TTL: Duration = Duration::from_secs(6);
/// Minimum interval between "I'm typing" notifications for one peer.
const TYPING_RESEND: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Disconnected,
    Connecting,
    /// Connected; waiting for (or performing) login/registration.
    Connected,
    LoggedIn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Incoming,
    Outgoing,
    /// Sent by us, not yet acknowledged by the server.
    Pending,
    /// Away/N/A message of the peer.
    AutoReply,
    System,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatLine {
    pub kind: LineKind,
    pub text: String,
    pub timestamp: Timestamp,
    pub id: Option<i64>,
    pub local_id: Option<u64>,
    /// Received from the offline queue.
    pub offline: bool,
    /// Stored by the server for later delivery (peer offline).
    pub queued: bool,
}

impl ChatLine {
    fn system(text: impl Into<String>) -> ChatLine {
        ChatLine {
            kind: LineKind::System,
            text: text.into(),
            timestamp: now(),
            id: None,
            local_id: None,
            offline: false,
            queued: false,
        }
    }

    fn from_message(m: &ChatMessage, me: Uin) -> ChatLine {
        ChatLine {
            kind: if m.from == me {
                LineKind::Outgoing
            } else {
                LineKind::Incoming
            },
            text: m.text.clone(),
            timestamp: m.timestamp,
            id: Some(m.id),
            local_id: None,
            offline: false,
            queued: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Chat {
    pub lines: Vec<ChatLine>,
    pub unread: usize,
    typing_until: Option<Instant>,
    last_typing_sent: Option<Instant>,
    history_requested: bool,
    pub has_more_history: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TransferState {
    /// Waiting for the receiver to accept.
    Offered,
    Active,
    Completed,
    Rejected,
    Failed(String),
}

impl TransferState {
    pub fn is_finished(&self) -> bool {
        matches!(
            self,
            TransferState::Completed | TransferState::Rejected | TransferState::Failed(_)
        )
    }
}

#[derive(Clone, Debug)]
pub struct Transfer {
    pub id: u64,
    pub peer: Uin,
    pub incoming: bool,
    pub file_name: String,
    pub size: u64,
    pub bytes: u64,
    pub state: TransferState,
    pub path: Option<PathBuf>,
    pub started: Instant,
}

impl Transfer {
    pub fn fraction(&self) -> f32 {
        if self.size == 0 {
            1.0
        } else {
            (self.bytes as f64 / self.size as f64) as f32
        }
    }
}

#[derive(Clone, Debug)]
pub struct AuthRequest {
    pub from: UserSummary,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Info(String),
    Error(String),
}

/// Things the UI may want to react to.
#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    Sound(SoundKind),
    Connected,
    LoggedIn,
    LoginFailed(String),
    Registered(Uin),
    RegisterFailed(String),
    Disconnected(String),
    Kicked(String),
    IncomingMessage { from: Uin },
    AuthRequest { from: Uin },
    AuthReply { from: Uin, granted: bool },
    FileOffer { transfer_id: u64, from: Uin },
    UserInfo(Uin),
    SearchResults,
    ProfileUpdated,
    PasswordChanged,
    ContactOnline(Uin),
}

#[derive(Debug)]
pub struct Model {
    pub phase: Phase,
    pub server: Option<String>,
    pub server_name: String,
    pub motd: String,
    pub tls: Option<TlsInfo>,
    pub me: Option<UserInfo>,
    pub status: Status,
    pub away_message: Option<String>,
    pub contacts: BTreeMap<Uin, ContactEntry>,
    /// Nicknames of users that are not contacts (strangers who wrote to us).
    pub names: HashMap<Uin, String>,
    pub chats: HashMap<Uin, Chat>,
    pub auth_requests: Vec<AuthRequest>,
    pub search_results: Option<Vec<SearchResult>>,
    pub user_info: HashMap<Uin, UserInfo>,
    pub transfers: BTreeMap<u64, Transfer>,
    pub notices: Vec<Notice>,
    pub last_disconnect: Option<String>,
    next_local_id: u64,
}

impl Default for Model {
    fn default() -> Self {
        Model::new()
    }
}

pub fn now() -> Timestamp {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `HH:MM` for today, `YYYY-MM-DD HH:MM` otherwise (local time).
pub fn format_time(ts: Timestamp) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_opt(ts, 0).single() {
        Some(t) if t.date_naive() == Local::now().date_naive() => t.format("%H:%M").to_string(),
        Some(t) => t.format("%Y-%m-%d %H:%M").to_string(),
        None => String::new(),
    }
}

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

impl Model {
    pub fn new() -> Model {
        Model {
            phase: Phase::Disconnected,
            server: None,
            server_name: String::new(),
            motd: String::new(),
            tls: None,
            me: None,
            status: Status::Offline,
            away_message: None,
            contacts: BTreeMap::new(),
            names: HashMap::new(),
            chats: HashMap::new(),
            auth_requests: Vec::new(),
            search_results: None,
            user_info: HashMap::new(),
            transfers: BTreeMap::new(),
            notices: Vec::new(),
            last_disconnect: None,
            next_local_id: 1,
        }
    }

    /// Clears session state; call right before starting a new connection.
    pub fn begin_connecting(&mut self) {
        let last = self.last_disconnect.take();
        *self = Model::new();
        self.last_disconnect = last;
        self.phase = Phase::Connecting;
    }

    pub fn my_uin(&self) -> Option<Uin> {
        self.me.as_ref().map(|m| m.uin)
    }

    pub fn display_name(&self, uin: Uin) -> String {
        if let Some(c) = self.contacts.get(&uin) {
            return c.nickname.clone();
        }
        if let Some(me) = &self.me {
            if me.uin == uin {
                return me.nickname.clone();
            }
        }
        if let Some(n) = self.names.get(&uin) {
            return n.clone();
        }
        uin.to_string()
    }

    pub fn contact_status(&self, uin: Uin) -> Status {
        self.contacts
            .get(&uin)
            .map_or(Status::Offline, |c| c.status)
    }

    /// Contacts sorted by availability, then nickname.
    pub fn contacts_sorted(&self) -> Vec<&ContactEntry> {
        let mut v: Vec<&ContactEntry> = self.contacts.values().collect();
        v.sort_by(|a, b| {
            a.status
                .sort_rank()
                .cmp(&b.status.sort_rank())
                .then_with(|| a.nickname.to_lowercase().cmp(&b.nickname.to_lowercase()))
        });
        v
    }

    /// People with a conversation who are not in the contact list.
    pub fn strangers(&self) -> Vec<Uin> {
        let mut v: Vec<Uin> = self
            .chats
            .keys()
            .filter(|u| !self.contacts.contains_key(u))
            .copied()
            .collect();
        v.sort();
        v
    }

    pub fn unread(&self, peer: Uin) -> usize {
        self.chats.get(&peer).map_or(0, |c| c.unread)
    }

    pub fn total_unread(&self) -> usize {
        self.chats.values().map(|c| c.unread).sum()
    }

    pub fn is_peer_typing(&self, peer: Uin) -> bool {
        self.chats
            .get(&peer)
            .and_then(|c| c.typing_until)
            .is_some_and(|t| t > Instant::now())
    }

    pub fn take_notices(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    pub fn chat(&mut self, peer: Uin) -> &mut Chat {
        self.chats.entry(peer).or_default()
    }

    /// Opens (or focuses) a conversation; returns a history request the first
    /// time.
    pub fn open_chat(&mut self, peer: Uin) -> Option<ClientMsg> {
        let chat = self.chat(peer);
        chat.unread = 0;
        if chat.history_requested {
            return None;
        }
        chat.history_requested = true;
        Some(ClientMsg::GetHistory {
            with: peer,
            before_id: None,
            limit: HISTORY_PAGE,
        })
    }

    pub fn mark_read(&mut self, peer: Uin) {
        if let Some(c) = self.chats.get_mut(&peer) {
            c.unread = 0;
        }
    }

    /// Request for the page of history before the oldest message shown.
    pub fn load_older(&mut self, peer: Uin) -> Option<ClientMsg> {
        let chat = self.chats.get(&peer)?;
        if !chat.has_more_history {
            return None;
        }
        let oldest = chat.lines.iter().filter_map(|l| l.id).min();
        Some(ClientMsg::GetHistory {
            with: peer,
            before_id: oldest,
            limit: HISTORY_PAGE,
        })
    }

    /// Adds a pending line and returns the message to send.
    pub fn compose_message(&mut self, to: Uin, text: &str) -> Option<ClientMsg> {
        let text = text.trim_end();
        if text.trim().is_empty() {
            return None;
        }
        let local_id = self.next_local_id;
        self.next_local_id += 1;
        let chat = self.chat(to);
        chat.last_typing_sent = None;
        chat.lines.push(ChatLine {
            kind: LineKind::Pending,
            text: text.to_string(),
            timestamp: now(),
            id: None,
            local_id: Some(local_id),
            offline: false,
            queued: false,
        });
        Some(ClientMsg::SendMessage {
            to,
            text: text.to_string(),
            local_id,
        })
    }

    /// Call whenever the input box for `peer` changes. Returns a typing
    /// notification when one should be sent.
    pub fn typing_changed(&mut self, peer: Uin, has_text: bool) -> Option<ClientMsg> {
        let online = self.contact_status(peer).is_online() || !self.contacts.contains_key(&peer);
        let chat = self.chat(peer);
        if has_text {
            let due = chat
                .last_typing_sent
                .is_none_or(|t| t.elapsed() >= TYPING_RESEND);
            if due && online {
                chat.last_typing_sent = Some(Instant::now());
                return Some(ClientMsg::Typing {
                    to: peer,
                    typing: true,
                });
            }
        } else if chat.last_typing_sent.take().is_some() {
            return Some(ClientMsg::Typing {
                to: peer,
                typing: false,
            });
        }
        None
    }

    /// Updates our own status locally and returns the message announcing it.
    pub fn set_status(&mut self, status: Status, away_message: Option<String>) -> ClientMsg {
        self.status = status;
        self.away_message = away_message.clone().filter(|_| status.is_away_like());
        ClientMsg::SetStatus {
            status,
            away_message: self.away_message.clone(),
        }
    }

    /// Accepts or denies a pending authorization request.
    pub fn answer_auth(&mut self, from: Uin, grant: bool, message: &str) -> ClientMsg {
        self.auth_requests.retain(|r| r.from.uin != from);
        ClientMsg::AuthRespond {
            uin: from,
            grant,
            message: message.to_string(),
        }
    }

    fn system_line(&mut self, peer: Uin, text: impl Into<String>) {
        self.chat(peer).lines.push(ChatLine::system(text));
    }

    pub fn apply(&mut self, ev: ClientEvent) -> Vec<Signal> {
        match ev {
            ClientEvent::Connected { server, tls } => {
                self.phase = Phase::Connected;
                self.server = Some(server);
                self.tls = tls;
                vec![Signal::Connected]
            }
            ClientEvent::Server(msg) => self.on_server(msg),
            ClientEvent::Transfer(t) => self.on_transfer(t),
            ClientEvent::LocalError(e) => {
                self.notices.push(Notice::Error(e));
                vec![]
            }
            ClientEvent::Disconnected { reason } => {
                self.phase = Phase::Disconnected;
                self.status = Status::Offline;
                for c in self.contacts.values_mut() {
                    c.status = Status::Offline;
                }
                for t in self.transfers.values_mut() {
                    if !t.state.is_finished() {
                        t.state = TransferState::Failed("Disconnected".into());
                    }
                }
                self.last_disconnect = Some(reason.clone());
                vec![Signal::Disconnected(reason)]
            }
        }
    }

    fn on_server(&mut self, msg: ServerMsg) -> Vec<Signal> {
        let me = self.my_uin().unwrap_or(0);
        match msg {
            ServerMsg::Hello {
                server_name, motd, ..
            } => {
                self.server_name = server_name;
                self.motd = motd;
                vec![]
            }
            ServerMsg::Registered { uin } => vec![Signal::Registered(uin)],
            ServerMsg::RegisterFailed { reason } => vec![Signal::RegisterFailed(reason)],
            ServerMsg::LoginOk {
                info,
                status,
                contacts,
            } => {
                self.phase = Phase::LoggedIn;
                self.me = Some(info);
                self.status = status;
                self.contacts = contacts.into_iter().map(|c| (c.uin, c)).collect();
                vec![Signal::LoggedIn]
            }
            ServerMsg::LoginFailed { reason } => vec![Signal::LoginFailed(reason)],
            ServerMsg::Kicked { reason } => vec![Signal::Kicked(reason)],
            ServerMsg::Pong => vec![],
            ServerMsg::Error { message } => {
                self.notices.push(Notice::Error(message));
                vec![]
            }
            ServerMsg::Presence {
                uin,
                status,
                away_message,
            } => {
                let Some(c) = self.contacts.get_mut(&uin) else {
                    return vec![];
                };
                let was_online = c.status.is_online();
                c.status = status;
                c.away_message = away_message;
                if !status.is_online() {
                    if let Some(chat) = self.chats.get_mut(&uin) {
                        chat.typing_until = None;
                    }
                }
                if !was_online && status.is_online() {
                    vec![Signal::ContactOnline(uin), Signal::Sound(SoundKind::ContactOnline)]
                } else {
                    vec![]
                }
            }
            ServerMsg::UserInfo { info } => {
                let uin = info.uin;
                self.names.insert(uin, info.nickname.clone());
                self.user_info.insert(uin, info);
                vec![Signal::UserInfo(uin)]
            }
            ServerMsg::ProfileUpdated { info } => {
                self.user_info.insert(info.uin, info.clone());
                self.me = Some(info);
                self.notices.push(Notice::Info("Profile saved".into()));
                vec![Signal::ProfileUpdated]
            }
            ServerMsg::PasswordChanged => {
                self.notices.push(Notice::Info("Password changed".into()));
                vec![Signal::PasswordChanged]
            }
            ServerMsg::SearchResults { results } => {
                self.search_results = Some(results);
                vec![Signal::SearchResults]
            }
            ServerMsg::ContactAdded { contact } => {
                let text = if contact.authorized {
                    format!("{} was added to your contact list", contact.nickname)
                } else {
                    format!(
                        "Authorization request sent to {}. You will see their status once they accept.",
                        contact.nickname
                    )
                };
                self.notices.push(Notice::Info(text));
                self.names.remove(&contact.uin);
                self.contacts.insert(contact.uin, contact);
                vec![]
            }
            ServerMsg::ContactUpdated { contact } => {
                self.contacts.insert(contact.uin, contact);
                vec![]
            }
            ServerMsg::ContactRemoved { uin } => {
                if let Some(c) = self.contacts.remove(&uin) {
                    self.names.insert(uin, c.nickname);
                }
                vec![]
            }
            ServerMsg::NicknameChanged { uin, nickname } => {
                if let Some(c) = self.contacts.get_mut(&uin) {
                    c.nickname = nickname;
                } else {
                    self.names.insert(uin, nickname);
                }
                vec![]
            }
            ServerMsg::AuthRequest { from, message } => {
                let uin = from.uin;
                if !self.contacts.contains_key(&uin) {
                    self.names.insert(uin, from.nickname.clone());
                }
                self.auth_requests.retain(|r| r.from.uin != uin);
                self.auth_requests.push(AuthRequest { from, message });
                vec![
                    Signal::AuthRequest { from: uin },
                    Signal::Sound(SoundKind::Auth),
                ]
            }
            ServerMsg::AuthReply {
                from,
                granted,
                message,
            } => {
                let mut text = if granted {
                    format!("{} authorized you to add them", from.nickname)
                } else {
                    format!("{} declined your authorization request", from.nickname)
                };
                if !message.trim().is_empty() {
                    text.push_str(&format!(": \"{}\"", message.trim()));
                }
                self.notices.push(Notice::Info(text));
                vec![
                    Signal::AuthReply {
                        from: from.uin,
                        granted,
                    },
                    Signal::Sound(SoundKind::Auth),
                ]
            }
            ServerMsg::YouWereAdded { by } => {
                self.notices.push(Notice::Info(format!(
                    "{} ({}) added you to their contact list",
                    by.nickname, by.uin
                )));
                if !self.contacts.contains_key(&by.uin) {
                    self.names.insert(by.uin, by.nickname);
                }
                vec![]
            }
            ServerMsg::Message {
                message,
                from_nickname,
                offline,
            } => {
                let from = message.from;
                if !self.contacts.contains_key(&from) {
                    self.names.insert(from, from_nickname);
                }
                let mut line = ChatLine::from_message(&message, me);
                line.offline = offline;
                let chat = self.chat(from);
                if !chat.lines.iter().any(|l| l.id == Some(message.id)) {
                    chat.lines.push(line);
                    chat.unread += 1;
                }
                chat.typing_until = None;
                vec![
                    Signal::IncomingMessage { from },
                    Signal::Sound(SoundKind::Message),
                ]
            }
            ServerMsg::MessageSent {
                local_id,
                message,
                queued,
            } => {
                let chat = self.chat(message.to);
                match chat
                    .lines
                    .iter_mut()
                    .find(|l| l.local_id == Some(local_id))
                {
                    Some(line) => {
                        line.kind = LineKind::Outgoing;
                        line.id = Some(message.id);
                        line.timestamp = message.timestamp;
                        line.queued = queued;
                    }
                    None => {
                        let mut line = ChatLine::from_message(&message, me);
                        line.queued = queued;
                        chat.lines.push(line);
                    }
                }
                vec![]
            }
            ServerMsg::AutoReply { from, status, text } => {
                let chat = self.chat(from);
                // Show each distinct auto-reply only once in a row.
                let dup = chat
                    .lines
                    .iter()
                    .rev()
                    .find(|l| l.kind == LineKind::AutoReply)
                    .is_some_and(|l| l.text == text);
                if !dup {
                    chat.lines.push(ChatLine {
                        kind: LineKind::AutoReply,
                        text,
                        timestamp: now(),
                        id: None,
                        local_id: None,
                        offline: false,
                        queued: false,
                    });
                }
                if let Some(c) = self.contacts.get_mut(&from) {
                    c.status = status;
                }
                vec![]
            }
            ServerMsg::Typing { from, typing } => {
                let chat = self.chat(from);
                chat.typing_until = typing.then(|| Instant::now() + TYPING_TTL);
                vec![]
            }
            ServerMsg::History {
                with,
                messages,
                has_more,
            } => {
                let chat = self.chats.entry(with).or_default();
                chat.history_requested = true;
                chat.has_more_history = has_more;
                let known: HashSet<i64> = chat.lines.iter().filter_map(|l| l.id).collect();
                let older: Vec<ChatLine> = messages
                    .iter()
                    .filter(|m| !known.contains(&m.id))
                    .map(|m| ChatLine::from_message(m, me))
                    .collect();
                if !older.is_empty() {
                    chat.lines.splice(0..0, older);
                }
                vec![]
            }
            // File messages are consumed by the network layer.
            ServerMsg::FileOfferSent { .. }
            | ServerMsg::FileOffer { .. }
            | ServerMsg::FileResponse { .. }
            | ServerMsg::FileChunk { .. }
            | ServerMsg::FileDone { .. }
            | ServerMsg::FileCancelled { .. } => vec![],
        }
    }

    fn on_transfer(&mut self, ev: TransferEvent) -> Vec<Signal> {
        match ev {
            TransferEvent::Incoming {
                transfer_id,
                from,
                file_name,
                size,
            } => {
                if !self.contacts.contains_key(&from.uin) {
                    self.names.insert(from.uin, from.nickname.clone());
                }
                self.system_line(
                    from.uin,
                    format!(
                        "{} wants to send you \"{file_name}\" ({})",
                        from.nickname,
                        format_size(size)
                    ),
                );
                self.chat(from.uin).unread += 1;
                self.transfers.insert(
                    transfer_id,
                    Transfer {
                        id: transfer_id,
                        peer: from.uin,
                        incoming: true,
                        file_name,
                        size,
                        bytes: 0,
                        state: TransferState::Offered,
                        path: None,
                        started: Instant::now(),
                    },
                );
                vec![
                    Signal::FileOffer {
                        transfer_id,
                        from: from.uin,
                    },
                    Signal::Sound(SoundKind::FileOffer),
                ]
            }
            TransferEvent::Outgoing {
                transfer_id,
                to,
                file_name,
                size,
                path,
            } => {
                self.system_line(
                    to,
                    format!(
                        "Offering \"{file_name}\" ({}); waiting for {} to accept",
                        format_size(size),
                        self.display_name(to)
                    ),
                );
                self.transfers.insert(
                    transfer_id,
                    Transfer {
                        id: transfer_id,
                        peer: to,
                        incoming: false,
                        file_name,
                        size,
                        bytes: 0,
                        state: TransferState::Offered,
                        path: Some(path),
                        started: Instant::now(),
                    },
                );
                vec![]
            }
            TransferEvent::Started { transfer_id, path } => {
                if let Some(t) = self.transfers.get_mut(&transfer_id) {
                    t.state = TransferState::Active;
                    t.path = Some(path);
                    t.started = Instant::now();
                }
                vec![]
            }
            TransferEvent::Progress { transfer_id, bytes } => {
                if let Some(t) = self.transfers.get_mut(&transfer_id) {
                    t.bytes = bytes;
                }
                vec![]
            }
            TransferEvent::Completed { transfer_id, path } => {
                if let Some(t) = self.transfers.get_mut(&transfer_id) {
                    t.state = TransferState::Completed;
                    t.bytes = t.size;
                    t.path = Some(path.clone());
                    let (peer, text) = if t.incoming {
                        (t.peer, format!("Received \"{}\" -> {}", t.file_name, path.display()))
                    } else {
                        (t.peer, format!("Sent \"{}\"", t.file_name))
                    };
                    self.system_line(peer, text);
                }
                vec![]
            }
            TransferEvent::Failed {
                transfer_id,
                reason,
            } => {
                if let Some(t) = self.transfers.get_mut(&transfer_id) {
                    if t.state.is_finished() {
                        return vec![];
                    }
                    t.state = TransferState::Failed(reason.clone());
                    let (peer, text) = (
                        t.peer,
                        format!("Transfer of \"{}\" failed: {reason}", t.file_name),
                    );
                    self.system_line(peer, text);
                }
                vec![]
            }
            TransferEvent::Rejected { transfer_id } => {
                if let Some(t) = self.transfers.get_mut(&transfer_id) {
                    t.state = TransferState::Rejected;
                    let (peer, text) = (t.peer, format!("\"{}\" was declined", t.file_name));
                    self.system_line(peer, text);
                }
                vec![]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn logged_in() -> Model {
        let mut m = Model::new();
        m.apply(ClientEvent::Connected {
            server: "x:1".into(),
            tls: None,
        });
        m.apply(ClientEvent::Server(ServerMsg::LoginOk {
            info: UserInfo {
                uin: 1,
                nickname: "me".into(),
                ..Default::default()
            },
            status: Status::Online,
            contacts: vec![ContactEntry {
                uin: 2,
                nickname: "bob".into(),
                authorized: true,
                status: Status::Offline,
                away_message: None,
            }],
        }));
        m
    }

    #[test]
    fn pending_message_is_confirmed() {
        let mut m = logged_in();
        let Some(ClientMsg::SendMessage { local_id, .. }) = m.compose_message(2, "hi") else {
            panic!()
        };
        assert_eq!(m.chats[&2].lines[0].kind, LineKind::Pending);
        m.apply(ClientEvent::Server(ServerMsg::MessageSent {
            local_id,
            message: ChatMessage {
                id: 10,
                from: 1,
                to: 2,
                text: "hi".into(),
                timestamp: 5,
            },
            queued: true,
        }));
        let line = &m.chats[&2].lines[0];
        assert_eq!(line.kind, LineKind::Outgoing);
        assert!(line.queued);
        assert_eq!(line.id, Some(10));
    }

    #[test]
    fn history_is_prepended_without_duplicates() {
        let mut m = logged_in();
        let msg = |id, from, to| ChatMessage {
            id,
            from,
            to,
            text: format!("m{id}"),
            timestamp: id,
        };
        m.apply(ClientEvent::Server(ServerMsg::Message {
            message: msg(3, 2, 1),
            from_nickname: "bob".into(),
            offline: false,
        }));
        m.apply(ClientEvent::Server(ServerMsg::History {
            with: 2,
            messages: vec![msg(1, 1, 2), msg(2, 2, 1), msg(3, 2, 1)],
            has_more: false,
        }));
        let ids: Vec<_> = m.chats[&2].lines.iter().map(|l| l.id.unwrap()).collect();
        assert_eq!(ids, [1, 2, 3]);
        assert_eq!(m.chats[&2].lines[0].kind, LineKind::Outgoing);
    }

    #[test]
    fn presence_online_signals_sound() {
        let mut m = logged_in();
        let sig = m.apply(ClientEvent::Server(ServerMsg::Presence {
            uin: 2,
            status: Status::Away,
            away_message: Some("brb".into()),
        }));
        assert!(sig.contains(&Signal::Sound(SoundKind::ContactOnline)));
        assert_eq!(m.contacts_sorted()[0].status, Status::Away);
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1.5 KB");
    }
}
