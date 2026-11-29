//! Client library shared by the GUI and terminal frontends of the ICQ clone.
//!
//! * [`net`]: background connection, TLS, file transfers.
//! * [`model`]: client-side state (contacts, chats, transfers) fed by events.
//! * [`config`]: persisted settings.
//! * [`sound`]: notification sounds.

pub mod config;
pub mod model;
pub mod net;
pub mod sound;
pub mod tls;

pub use icq_protocol as protocol;
pub use model::{Model, Signal};
pub use net::{ClientEvent, Command, ConnectOptions, Connection, TransferEvent};
pub use tls::TlsInfo;
