//! Runs a real server (with TLS) and drives two clients through the main
//! features: registration, login, authorization, presence, messaging,
//! offline messages, history, typing notifications, file transfer and
//! certificate pinning.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use icq_client::model::{LineKind, Phase, TransferState};
use icq_client::protocol::*;
use icq_client::{ClientEvent, Command, ConnectOptions, Connection, Model, Signal};
use icq_server::db::Db;
use icq_server::{tls, Server, ServerConfig};

const TIMEOUT: Duration = Duration::from_secs(15);

fn start_server(dir: &Path) -> String {
    let setup = tls::load_or_generate(&dir.join("cert.pem"), &dir.join("key.pem"), &[]).unwrap();
    let db = Db::open(&dir.join("icq.db")).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let server = Server::bind(ServerConfig {
                listen: "127.0.0.1:0".parse().unwrap(),
                db,
                tls: Some(setup.config),
                server_name: "test".into(),
                motd: "hi".into(),
            })
            .await
            .unwrap();
            tx.send(server.local_addr()).unwrap();
            server.run().await.unwrap();
        });
    });
    rx.recv().unwrap().to_string()
}

struct Client {
    conn: Connection,
    rx: Receiver<ClientEvent>,
    model: Model,
    signals: Vec<Signal>,
}

impl Client {
    fn connect(server: &str, home: &Path) -> Client {
        Self::connect_with(server, home, false)
    }

    fn connect_with(server: &str, home: &Path, trust_new: bool) -> Client {
        let opts = ConnectOptions {
            server: server.to_string(),
            tls: true,
            trust_new_certificate: trust_new,
            download_dir: home.join("downloads"),
            known_servers: Some(home.join("known_servers.json")),
        };
        let (conn, rx) = Connection::start(opts, || {});
        let mut model = Model::new();
        model.begin_connecting();
        let mut c = Client {
            conn,
            rx,
            model,
            signals: vec![],
        };
        c.wait_signal(|s| matches!(s, Signal::Connected));
        c
    }

    fn pump_until(&mut self, mut done: impl FnMut(&ClientEvent, &[Signal], &Model) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let ev = self
                .rx
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("timed out; model: {:#?}", self.model.phase));
            if let ClientEvent::Disconnected { reason } = &ev {
                if !matches!(self.model.phase, Phase::Connecting | Phase::Connected | Phase::LoggedIn) {
                    panic!("disconnected: {reason}");
                }
            }
            let sigs = self.model.apply(ev.clone());
            self.signals.extend(sigs.iter().cloned());
            if done(&ev, &sigs, &self.model) {
                return;
            }
        }
    }

    fn wait_signal(&mut self, f: impl Fn(&Signal) -> bool) -> Signal {
        let mut found = None;
        self.pump_until(|_, sigs, _| {
            found = sigs.iter().find(|s| f(s)).cloned();
            found.is_some()
        });
        found.unwrap()
    }

    fn wait_model(&mut self, f: impl Fn(&Model) -> bool) {
        if f(&self.model) {
            return;
        }
        self.pump_until(|_, _, m| f(m));
    }

    fn send(&self, msg: ClientMsg) {
        self.conn.send(msg);
    }

    fn register(&mut self, nick: &str) -> Uin {
        self.send(ClientMsg::Register {
            password: "secret".into(),
            nickname: nick.into(),
            first_name: nick.into(),
            last_name: "Tester".into(),
            email: format!("{nick}@example.org"),
        });
        match self.wait_signal(|s| matches!(s, Signal::Registered(_) | Signal::RegisterFailed(_))) {
            Signal::Registered(uin) => uin,
            other => panic!("{other:?}"),
        }
    }

    fn login(&mut self, uin: Uin, status: Status) {
        self.send(ClientMsg::Login {
            uin,
            password: "secret".into(),
            status,
            protocol_version: PROTOCOL_VERSION,
        });
        match self.wait_signal(|s| matches!(s, Signal::LoggedIn | Signal::LoginFailed(_))) {
            Signal::LoggedIn => {}
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn full_session() {
    let tmp = tempfile::tempdir().unwrap();
    let server = start_server(&tmp.path().join("server"));
    let home_a = tmp.path().join("alice");
    let home_b = tmp.path().join("bob");

    let mut alice = Client::connect(&server, &home_a);
    assert!(alice.model.tls.as_ref().unwrap().newly_trusted);
    let a = alice.register("alice");
    let b = alice.register("bob");
    assert_eq!(a, FIRST_UIN);
    assert_eq!(b, FIRST_UIN + 1);
    alice.login(a, Status::Online);

    // Wrong password is rejected.
    let mut bob = Client::connect(&server, &home_b);
    bob.send(ClientMsg::Login {
        uin: b,
        password: "nope".into(),
        status: Status::Online,
        protocol_version: PROTOCOL_VERSION,
    });
    bob.wait_signal(|s| matches!(s, Signal::LoginFailed(_)));
    bob.login(b, Status::Online);

    // Search.
    alice.send(ClientMsg::Search {
        query: SearchQuery {
            text: Some("bo".into()),
            ..Default::default()
        },
    });
    alice.wait_signal(|s| *s == Signal::SearchResults);
    let results = alice.model.search_results.clone().unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].online);

    // Alice adds Bob: authorization required by default.
    alice.send(ClientMsg::AddContact {
        uin: b,
        request_message: "please add me".into(),
    });
    alice.wait_model(|m| m.contacts.contains_key(&b));
    assert!(!alice.model.contacts[&b].authorized);
    assert_eq!(alice.model.contacts[&b].status, Status::Offline);
    bob.wait_signal(|s| *s == Signal::AuthRequest { from: a });
    assert_eq!(bob.model.auth_requests[0].message, "please add me");
    let reply = bob.model.answer_auth(a, true, "welcome");
    bob.send(reply);
    alice.wait_signal(|s| matches!(s, Signal::AuthReply { granted: true, .. }));
    alice.wait_model(|m| m.contacts[&b].authorized && m.contacts[&b].status == Status::Online);

    // Bob adds Alice; then sets Away with a message.
    bob.send(ClientMsg::AddContact {
        uin: a,
        request_message: String::new(),
    });
    alice.wait_signal(|s| matches!(s, Signal::AuthRequest { .. }));
    let reply = alice.model.answer_auth(b, true, "");
    alice.send(reply);
    bob.wait_model(|m| m.contacts.get(&a).is_some_and(|c| c.authorized && c.status.is_online()));

    let msg = bob
        .model
        .set_status(Status::Away, Some("out for lunch".into()));
    bob.send(msg);
    alice.wait_model(|m| m.contacts[&b].status == Status::Away);
    assert_eq!(
        alice.model.contacts[&b].away_message.as_deref(),
        Some("out for lunch")
    );

    // Typing + message + auto reply.
    let typing = alice.model.typing_changed(b, true).unwrap();
    alice.send(typing);
    bob.wait_model(|m| m.is_peer_typing(a));
    let msg = alice.model.compose_message(b, "Hello Bob!").unwrap();
    alice.send(msg);
    bob.wait_signal(|s| *s == Signal::IncomingMessage { from: a });
    assert!(!bob.model.is_peer_typing(a));
    assert_eq!(bob.model.chats[&a].lines.last().unwrap().text, "Hello Bob!");
    alice.wait_model(|m| {
        m.chats[&b]
            .lines
            .iter()
            .any(|l| l.kind == LineKind::AutoReply && l.text == "out for lunch")
    });
    assert_eq!(alice.model.chats[&b].lines[0].kind, LineKind::Outgoing);

    // Invisible looks offline to others.
    let msg = bob.model.set_status(Status::Invisible, None);
    bob.send(msg);
    alice.wait_model(|m| m.contacts[&b].status == Status::Offline);
    let msg = bob.model.set_status(Status::Online, None);
    bob.send(msg);
    alice.wait_model(|m| m.contacts[&b].status == Status::Online);

    // File transfer (bigger than one chunk, not a multiple of the chunk size).
    let payload: Vec<u8> = (0..(FILE_CHUNK_SIZE * 3 + 1234))
        .map(|i| (i * 31 % 251) as u8)
        .collect();
    let src = tmp.path().join("photo.bin");
    std::fs::write(&src, &payload).unwrap();
    alice.conn.command(Command::SendFile {
        to: b,
        path: src.clone(),
    });
    let Signal::FileOffer { transfer_id, .. } =
        bob.wait_signal(|s| matches!(s, Signal::FileOffer { .. }))
    else {
        unreachable!()
    };
    bob.conn.command(Command::AcceptFile { transfer_id });
    bob.wait_model(|m| m.transfers.get(&transfer_id).is_some_and(|t| t.state == TransferState::Completed));
    let saved: PathBuf = bob.model.transfers[&transfer_id].path.clone().unwrap();
    assert_eq!(std::fs::read(&saved).unwrap(), payload);
    alice.wait_model(|m| {
        m.transfers
            .values()
            .any(|t| t.state == TransferState::Completed)
    });

    // Declined transfer.
    alice.conn.command(Command::SendFile { to: b, path: src });
    let Signal::FileOffer { transfer_id, .. } =
        bob.wait_signal(|s| matches!(s, Signal::FileOffer { .. }))
    else {
        unreachable!()
    };
    bob.conn.command(Command::RejectFile { transfer_id });
    alice.wait_model(|m| m.transfers.get(&transfer_id).is_some_and(|t| t.state == TransferState::Rejected));

    // Offline messages: Bob disconnects, Alice writes, Bob logs back in.
    drop(bob);
    alice.wait_model(|m| m.contacts[&b].status == Status::Offline);
    let msg = alice.model.compose_message(b, "Are you there?").unwrap();
    alice.send(msg);
    alice.wait_model(|m| m.chats[&b].lines.iter().any(|l| l.queued));

    let mut bob = Client::connect(&server, &home_b);
    assert!(!bob.model.tls.as_ref().unwrap().newly_trusted);
    bob.login(b, Status::Online);
    bob.wait_model(|m| {
        m.chats
            .get(&a)
            .is_some_and(|c| c.lines.iter().any(|l| l.offline && l.text == "Are you there?"))
    });
    alice.wait_model(|m| m.contacts[&b].status == Status::Online);

    // History.
    let req = bob.model.open_chat(a).unwrap();
    bob.send(req);
    bob.wait_model(|m| m.chats[&a].lines.iter().filter(|l| l.id.is_some()).count() == 2);
    let texts: Vec<_> = bob.model.chats[&a]
        .lines
        .iter()
        .map(|l| l.text.as_str())
        .collect();
    assert_eq!(texts, ["Hello Bob!", "Are you there?"]);

    // Logging in elsewhere kicks the old session.
    let mut bob2 = Client::connect(&server, &home_b);
    bob2.login(b, Status::Online);
    bob.wait_signal(|s| matches!(s, Signal::Kicked(_)));
}

#[test]
fn changed_certificate_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("client");
    let server1 = start_server(&tmp.path().join("s1"));
    let c = Client::connect(&server1, &home);
    drop(c);

    // A different server (new certificate) pretending to be the same address.
    let server2 = start_server(&tmp.path().join("s2"));
    let known = home.join("known_servers.json");
    let mut map: std::collections::BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(&known).unwrap()).unwrap();
    let fp = map.remove(&server1).unwrap();
    map.insert(server2.clone(), fp);
    std::fs::write(&known, serde_json::to_string(&map).unwrap()).unwrap();

    let opts = ConnectOptions {
        server: server2.clone(),
        tls: true,
        trust_new_certificate: false,
        download_dir: home.join("dl"),
        known_servers: Some(known.clone()),
    };
    let (_conn, rx) = Connection::start(opts.clone(), || {});
    match rx.recv_timeout(TIMEOUT).unwrap() {
        ClientEvent::Disconnected { reason } => assert!(reason.contains("SECURITY WARNING"), "{reason}"),
        other => panic!("{other:?}"),
    }

    // Explicitly trusting the new certificate works and re-pins it.
    let (_conn, rx) = Connection::start(
        ConnectOptions {
            trust_new_certificate: true,
            ..opts
        },
        || {},
    );
    assert!(matches!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        ClientEvent::Connected { tls: Some(info), .. } if info.newly_trusted
    ));
}
