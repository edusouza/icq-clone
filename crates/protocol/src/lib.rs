//! Wire protocol shared by the ICQ clone server and its clients.
//!
//! Every frame on the wire is a 4-byte big-endian length followed by a JSON
//! document. Clients send [`ClientMsg`] and the server answers with
//! [`ServerMsg`]. Binary payloads (file chunks) are base64-encoded.

use std::fmt;
use std::io;
use std::marker::PhantomData;

use bytes::{Bytes, BytesMut};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio_util::codec::{Decoder, Encoder, LengthDelimitedCodec};

/// Bumped whenever an incompatible change is made to the messages below.
pub const PROTOCOL_VERSION: u32 = 1;
/// Classic ICQ/OSCAR port.
pub const DEFAULT_PORT: u16 = 5190;
/// Largest frame accepted by either side.
pub const MAX_FRAME_LEN: usize = 1024 * 1024;
/// Size of a file-transfer chunk before base64 encoding.
pub const FILE_CHUNK_SIZE: usize = 32 * 1024;
/// Largest file the server will relay.
pub const MAX_FILE_SIZE: u64 = 2 * 1024 * 1024 * 1024;
/// Longest text message accepted.
pub const MAX_MESSAGE_LEN: usize = 8 * 1024;
/// Uin of the first account created on a fresh server.
pub const FIRST_UIN: Uin = 100_000;

/// Universal Internet Number: the numeric identity of every account.
pub type Uin = u32;
/// Unix timestamp in seconds.
pub type Timestamp = i64;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Online,
    FreeForChat,
    Away,
    NotAvailable,
    Occupied,
    DoNotDisturb,
    Invisible,
    Offline,
}

impl Status {
    /// Statuses a user can pick for themselves.
    pub const SELECTABLE: [Status; 7] = [
        Status::Online,
        Status::FreeForChat,
        Status::Away,
        Status::NotAvailable,
        Status::Occupied,
        Status::DoNotDisturb,
        Status::Invisible,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Status::Online => "Online",
            Status::FreeForChat => "Free for Chat",
            Status::Away => "Away",
            Status::NotAvailable => "N/A",
            Status::Occupied => "Occupied",
            Status::DoNotDisturb => "DND",
            Status::Invisible => "Invisible",
            Status::Offline => "Offline",
        }
    }

    /// Whether the user is connected (invisible counts as connected).
    pub fn is_online(self) -> bool {
        self != Status::Offline
    }

    /// Statuses for which an away message makes sense.
    pub fn is_away_like(self) -> bool {
        matches!(
            self,
            Status::Away | Status::NotAvailable | Status::Occupied | Status::DoNotDisturb
        )
    }

    /// What other users see: invisible users look offline.
    pub fn visible(self) -> Status {
        if self == Status::Invisible {
            Status::Offline
        } else {
            self
        }
    }

    /// Ordering used for sorting contact lists (most available first).
    pub fn sort_rank(self) -> u8 {
        match self {
            Status::FreeForChat => 0,
            Status::Online => 1,
            Status::Away => 2,
            Status::Occupied => 3,
            Status::NotAvailable => 4,
            Status::DoNotDisturb => 5,
            Status::Invisible => 6,
            Status::Offline => 7,
        }
    }

    /// Parses user-typed names such as "away", "na", "dnd", "ffc".
    pub fn parse(s: &str) -> Option<Status> {
        let s = s.trim().to_ascii_lowercase().replace(['-', '_', ' ', '/'], "");
        Some(match s.as_str() {
            "online" | "on" => Status::Online,
            "freeforchat" | "ffc" | "free" | "chat" => Status::FreeForChat,
            "away" => Status::Away,
            "na" | "notavailable" | "n/a" => Status::NotAvailable,
            "occupied" | "busy" => Status::Occupied,
            "dnd" | "donotdisturb" => Status::DoNotDisturb,
            "invisible" | "inv" => Status::Invisible,
            "offline" | "off" => Status::Offline,
            _ => return None,
        })
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Gender {
    Female,
    Male,
    Other,
}

impl Gender {
    pub fn label(self) -> &'static str {
        match self {
            Gender::Female => "Female",
            Gender::Male => "Male",
            Gender::Other => "Other",
        }
    }
}

/// Public profile ("user details") of an account.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct UserInfo {
    pub uin: Uin,
    pub nickname: String,
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub last_name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub age: Option<u8>,
    #[serde(default)]
    pub gender: Option<Gender>,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub country: String,
    #[serde(default)]
    pub about: String,
    /// Others need this user's permission to add them to a contact list.
    #[serde(default = "default_true")]
    pub require_auth: bool,
}

fn default_true() -> bool {
    true
}

impl UserInfo {
    pub fn full_name(&self) -> String {
        format!("{} {}", self.first_name, self.last_name).trim().to_string()
    }
}

/// Editable part of a profile.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct ProfileUpdate {
    pub nickname: String,
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub age: Option<u8>,
    pub gender: Option<Gender>,
    pub city: String,
    pub country: String,
    pub about: String,
    pub require_auth: bool,
}

impl From<&UserInfo> for ProfileUpdate {
    fn from(u: &UserInfo) -> Self {
        ProfileUpdate {
            nickname: u.nickname.clone(),
            first_name: u.first_name.clone(),
            last_name: u.last_name.clone(),
            email: u.email.clone(),
            age: u.age,
            gender: u.gender,
            city: u.city.clone(),
            country: u.country.clone(),
            about: u.about.clone(),
            require_auth: u.require_auth,
        }
    }
}

/// Minimal identity of a user.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct UserSummary {
    pub uin: Uin,
    pub nickname: String,
}

/// An entry in the logged-in user's contact list.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ContactEntry {
    pub uin: Uin,
    pub nickname: String,
    /// False while waiting for the contact to grant authorization; presence
    /// is hidden until then.
    pub authorized: bool,
    pub status: Status,
    #[serde(default)]
    pub away_message: Option<String>,
}

/// A stored text message.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ChatMessage {
    pub id: i64,
    pub from: Uin,
    pub to: Uin,
    pub text: String,
    pub timestamp: Timestamp,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SearchQuery {
    /// Exact UIN match.
    #[serde(default)]
    pub uin: Option<Uin>,
    /// Case-insensitive substring of nickname, first/last name or e-mail.
    #[serde(default)]
    pub text: Option<String>,
    /// Only return users that are currently online (and visible).
    #[serde(default)]
    pub online_only: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SearchResult {
    pub uin: Uin,
    pub nickname: String,
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub online: bool,
    pub require_auth: bool,
}

/// Messages sent by a client.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg {
    /// Create a new account. The server answers with `Registered`.
    Register {
        password: String,
        nickname: String,
        #[serde(default)]
        first_name: String,
        #[serde(default)]
        last_name: String,
        #[serde(default)]
        email: String,
    },
    Login {
        uin: Uin,
        password: String,
        status: Status,
        protocol_version: u32,
    },
    Logout,
    Ping,
    SetStatus {
        status: Status,
        #[serde(default)]
        away_message: Option<String>,
    },
    GetUserInfo {
        uin: Uin,
    },
    UpdateProfile {
        profile: ProfileUpdate,
    },
    ChangePassword {
        old_password: String,
        new_password: String,
    },
    Search {
        query: SearchQuery,
    },
    /// Add a user to the contact list, asking for authorization if needed.
    AddContact {
        uin: Uin,
        #[serde(default)]
        request_message: String,
    },
    RemoveContact {
        uin: Uin,
    },
    /// Answer an authorization request from `uin`.
    AuthRespond {
        uin: Uin,
        grant: bool,
        #[serde(default)]
        message: String,
    },
    SendMessage {
        to: Uin,
        text: String,
        /// Echoed back in `MessageSent` so the client can match it.
        local_id: u64,
    },
    Typing {
        to: Uin,
        typing: bool,
    },
    /// Fetch stored conversation with `with`, newest first page.
    GetHistory {
        with: Uin,
        #[serde(default)]
        before_id: Option<i64>,
        limit: u32,
    },
    FileOffer {
        to: Uin,
        file_name: String,
        size: u64,
        /// Echoed back in `FileOfferSent`.
        token: u64,
    },
    FileRespond {
        transfer_id: u64,
        accept: bool,
    },
    FileChunk {
        transfer_id: u64,
        offset: u64,
        #[serde(with = "b64")]
        data: Vec<u8>,
    },
    FileDone {
        transfer_id: u64,
    },
    FileCancel {
        transfer_id: u64,
    },
}

/// Messages sent by the server.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    Hello {
        server_name: String,
        protocol_version: u32,
        #[serde(default)]
        motd: String,
    },
    Registered {
        uin: Uin,
    },
    RegisterFailed {
        reason: String,
    },
    LoginOk {
        info: UserInfo,
        status: Status,
        contacts: Vec<ContactEntry>,
    },
    LoginFailed {
        reason: String,
    },
    /// The session was closed by the server (e.g. same UIN logged in elsewhere).
    Kicked {
        reason: String,
    },
    Pong,
    /// Generic error tied to the last request.
    Error {
        message: String,
    },
    /// A contact's status changed.
    Presence {
        uin: Uin,
        status: Status,
        #[serde(default)]
        away_message: Option<String>,
    },
    UserInfo {
        info: UserInfo,
    },
    ProfileUpdated {
        info: UserInfo,
    },
    PasswordChanged,
    SearchResults {
        results: Vec<SearchResult>,
    },
    ContactAdded {
        contact: ContactEntry,
    },
    ContactUpdated {
        contact: ContactEntry,
    },
    ContactRemoved {
        uin: Uin,
    },
    NicknameChanged {
        uin: Uin,
        nickname: String,
    },
    /// Somebody wants to add you to their list.
    AuthRequest {
        from: UserSummary,
        message: String,
    },
    /// Answer to an authorization request you sent.
    AuthReply {
        from: UserSummary,
        granted: bool,
        message: String,
    },
    /// Informational: somebody added you (you did not require authorization).
    YouWereAdded {
        by: UserSummary,
    },
    Message {
        message: ChatMessage,
        from_nickname: String,
        /// Stored while you were offline.
        offline: bool,
    },
    MessageSent {
        local_id: u64,
        message: ChatMessage,
        /// The recipient was offline; message stored for later delivery.
        queued: bool,
    },
    /// Away/N/A/Occupied/DND message of the user you just wrote to.
    AutoReply {
        from: Uin,
        status: Status,
        text: String,
    },
    Typing {
        from: Uin,
        typing: bool,
    },
    History {
        with: Uin,
        /// Oldest first.
        messages: Vec<ChatMessage>,
        has_more: bool,
    },
    FileOfferSent {
        token: u64,
        transfer_id: u64,
    },
    FileOffer {
        transfer_id: u64,
        from: UserSummary,
        file_name: String,
        size: u64,
    },
    FileResponse {
        transfer_id: u64,
        accepted: bool,
    },
    FileChunk {
        transfer_id: u64,
        offset: u64,
        #[serde(with = "b64")]
        data: Vec<u8>,
    },
    FileDone {
        transfer_id: u64,
    },
    FileCancelled {
        transfer_id: u64,
        reason: String,
    },
}

/// Serde helper encoding `Vec<u8>` as a base64 string.
pub mod b64 {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(data: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(data))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        STANDARD.decode(s).map_err(serde::de::Error::custom)
    }
}

/// Length-prefixed JSON codec decoding `D` and encoding `E`.
pub struct JsonCodec<D, E> {
    inner: LengthDelimitedCodec,
    _marker: PhantomData<fn(E) -> D>,
}

impl<D, E> Default for JsonCodec<D, E> {
    fn default() -> Self {
        JsonCodec {
            inner: LengthDelimitedCodec::builder()
                .max_frame_length(MAX_FRAME_LEN)
                .new_codec(),
            _marker: PhantomData,
        }
    }
}

impl<D: DeserializeOwned, E> Decoder for JsonCodec<D, E> {
    type Item = D;
    type Error = io::Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<D>, io::Error> {
        match self.inner.decode(src)? {
            Some(frame) => serde_json::from_slice(&frame)
                .map(Some)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            None => Ok(None),
        }
    }
}

impl<D, E: Serialize> Encoder<E> for JsonCodec<D, E> {
    type Error = io::Error;

    fn encode(&mut self, item: E, dst: &mut BytesMut) -> Result<(), io::Error> {
        let json = serde_json::to_vec(&item)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        self.inner.encode(Bytes::from(json), dst)
    }
}

/// Codec used by the server: reads client messages, writes server messages.
pub type ServerCodec = JsonCodec<ClientMsg, ServerMsg>;
/// Codec used by clients: reads server messages, writes client messages.
pub type ClientCodec = JsonCodec<ServerMsg, ClientMsg>;

/// Appends the default port when `addr` has none.
pub fn with_default_port(addr: &str) -> String {
    let addr = addr.trim();
    let has_port = if let Some(rest) = addr.strip_prefix('[') {
        rest.contains("]:")
    } else {
        addr.matches(':').count() == 1
    };
    if has_port {
        addr.to_string()
    } else if addr.contains(':') && !addr.starts_with('[') {
        format!("[{addr}]:{DEFAULT_PORT}")
    } else {
        format!("{addr}:{DEFAULT_PORT}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_roundtrip_with_binary_payload() {
        let mut client: ClientCodec = JsonCodec::default();
        let mut server: ServerCodec = JsonCodec::default();
        let msg = ClientMsg::FileChunk {
            transfer_id: 7,
            offset: 0,
            data: vec![0, 1, 2, 254, 255],
        };
        let mut buf = BytesMut::new();
        client.encode(msg.clone(), &mut buf).unwrap();
        assert_eq!(server.decode(&mut buf).unwrap(), Some(msg));
    }

    #[test]
    fn status_parsing() {
        assert_eq!(Status::parse("N/A"), Some(Status::NotAvailable));
        assert_eq!(Status::parse("dnd"), Some(Status::DoNotDisturb));
        assert_eq!(Status::parse("free for chat"), Some(Status::FreeForChat));
        assert_eq!(Status::Invisible.visible(), Status::Offline);
    }

    #[test]
    fn default_port() {
        assert_eq!(with_default_port("localhost"), "localhost:5190");
        assert_eq!(with_default_port("example.org:9000"), "example.org:9000");
        assert_eq!(with_default_port("::1"), "[::1]:5190");
        assert_eq!(with_default_port("[::1]:4000"), "[::1]:4000");
    }
}
