//! Terminal client state, key handling and slash commands.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use icq_client::config::Profile;
use icq_client::model::{format_size, Notice, Phase, TransferState};
use icq_client::protocol::*;
use icq_client::sound;
use icq_client::{ClientEvent, Command, Connection, Model, Signal};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::form::{Field, Form};

const NOTICE_TTL: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Login,
    Register,
    Main,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Contacts,
    Input,
}

enum PendingAction {
    Login {
        uin: Uin,
        password: String,
        status: Status,
    },
    Register {
        password: String,
        nickname: String,
        first_name: String,
        last_name: String,
        email: String,
    },
}

/// A panel drawn over the chat area (help, search results, profiles...).
pub struct Overlay {
    pub title: String,
    pub lines: Vec<String>,
}

pub struct App {
    pub profile: Profile,
    pub model: Model,
    conn: Option<Connection>,
    rx: Option<Receiver<ClientEvent>>,
    pending: Option<PendingAction>,
    pub screen: Screen,
    pub login: Form,
    pub register: Form,
    /// Status line on the login/register screens: (text, is_error).
    pub form_message: Option<(String, bool)>,
    pub trust_new_cert: bool,
    pub cert_warning: bool,

    pub focus: Focus,
    pub selected: usize,
    pub current: Option<Uin>,
    pub input: String,
    /// Cursor position in chars.
    pub cursor: usize,
    /// Lines scrolled up from the bottom of the chat.
    pub scroll: usize,
    pub overlay: Option<Overlay>,
    pub notices: VecDeque<(Notice, Instant)>,
    pub quit: bool,
}

impl App {
    pub fn new(profile: Profile) -> App {
        let cfg = &profile.config;
        let login = Form::new(vec![
            Field::text("Server", cfg.server.clone()),
            Field::check("TLS", cfg.tls),
            Field::text("UIN", cfg.uin.map(|u| u.to_string()).unwrap_or_default()),
            Field::password("Password", cfg.password.clone().unwrap_or_default()),
            Field::check("Save password", cfg.save_password),
            Field::status("Status", cfg.initial_status),
        ]);
        let register = Form::new(vec![
            Field::text("Server", cfg.server.clone()),
            Field::check("TLS", cfg.tls),
            Field::text("Nickname", ""),
            Field::text("First name", ""),
            Field::text("Last name", ""),
            Field::text("E-mail", ""),
            Field::password("Password", ""),
            Field::password("Confirm", ""),
        ]);
        sound::set_enabled(cfg.sounds);
        let mut app = App {
            profile,
            model: Model::new(),
            conn: None,
            rx: None,
            pending: None,
            screen: Screen::Login,
            login,
            register,
            form_message: None,
            trust_new_cert: false,
            cert_warning: false,
            focus: Focus::Contacts,
            selected: 0,
            current: None,
            input: String::new(),
            cursor: 0,
            scroll: 0,
            overlay: None,
            notices: VecDeque::new(),
            quit: false,
        };
        if app.login.get("UIN").is_empty() {
            app.login.focus_label("UIN");
        } else {
            app.login.focus_label("Password");
        }
        app
    }

    // ---- networking -----------------------------------------------------

    fn connect(&mut self, server: String, tls: bool, action: PendingAction) {
        self.profile.config.server = server;
        self.profile.config.tls = tls;
        self.conn = None;
        self.rx = None;
        self.model.begin_connecting();
        let (conn, rx) = Connection::start(self.profile.connect_options(self.trust_new_cert), || {});
        self.trust_new_cert = false;
        self.conn = Some(conn);
        self.rx = Some(rx);
        self.pending = Some(action);
        self.form_message = Some(("Connecting...".into(), false));
    }

    fn send(&self, msg: ClientMsg) {
        if let Some(c) = &self.conn {
            c.send(msg);
        }
    }

    fn command(&self, cmd: Command) {
        if let Some(c) = &self.conn {
            c.command(cmd);
        }
    }

    fn save_profile(&mut self) {
        if let Err(e) = self.profile.save() {
            self.notify(Notice::Error(format!("Cannot save settings: {e:#}")));
        }
    }

    pub fn notify(&mut self, n: Notice) {
        self.notices.push_back((n, Instant::now()));
        while self.notices.len() > 4 {
            self.notices.pop_front();
        }
    }

    pub fn tick(&mut self) {
        let events: Vec<ClientEvent> = match &self.rx {
            Some(rx) => rx.try_iter().collect(),
            None => vec![],
        };
        for ev in events {
            let signals = self.model.apply(ev);
            for s in signals {
                self.on_signal(s);
            }
        }
        for n in self.model.take_notices() {
            self.notify(n);
        }
        self.notices.retain(|(_, t)| t.elapsed() < NOTICE_TTL);
        if self.screen == Screen::Main {
            if let Some(peer) = self.current {
                self.model.mark_read(peer);
            }
        }
    }

    fn on_signal(&mut self, s: Signal) {
        match s {
            Signal::Sound(kind) => sound::play(kind),
            Signal::Connected => match self.pending.take() {
                Some(PendingAction::Login {
                    uin,
                    password,
                    status,
                }) => {
                    self.form_message = Some(("Logging in...".into(), false));
                    self.send(ClientMsg::Login {
                        uin,
                        password,
                        status,
                        protocol_version: PROTOCOL_VERSION,
                    });
                }
                Some(PendingAction::Register {
                    password,
                    nickname,
                    first_name,
                    last_name,
                    email,
                }) => {
                    self.form_message = Some(("Registering...".into(), false));
                    self.send(ClientMsg::Register {
                        password,
                        nickname,
                        first_name,
                        last_name,
                        email,
                    });
                }
                None => {}
            },
            Signal::LoggedIn => {
                self.screen = Screen::Main;
                self.form_message = None;
                self.focus = Focus::Contacts;
                self.selected = 0;
                self.current = None;
                let tls = match &self.model.tls {
                    Some(info) if info.newly_trusted => format!(
                        " Server certificate pinned: {}",
                        &info.fingerprint[..23.min(info.fingerprint.len())]
                    ),
                    Some(_) => " Connection encrypted (TLS).".into(),
                    None => " WARNING: connection is NOT encrypted.".into(),
                };
                let motd = self.model.motd.clone();
                self.notify(Notice::Info(format!("{motd}{tls} Type /help for commands.")));
                if self.model.status.is_away_like() {
                    let msg = self.model.set_status(
                        self.model.status,
                        Some(self.profile.config.away_message.clone()),
                    );
                    self.send(msg);
                }
            }
            Signal::LoginFailed(reason) => {
                self.form_message = Some((format!("Login failed: {reason}"), true));
                self.conn = None;
            }
            Signal::Registered(uin) => {
                self.form_message = Some((
                    format!("Registration complete! Your new UIN is {uin}. Write it down and log in."),
                    false,
                ));
                self.login.set("UIN", uin.to_string());
                self.login.set("Password", self.register.get("Password").to_string());
                self.login.focus_label("Password");
                self.profile.config.uin = Some(uin);
                self.save_profile();
                self.screen = Screen::Login;
                self.conn = None;
            }
            Signal::RegisterFailed(reason) => {
                self.form_message = Some((format!("Registration failed: {reason}"), true));
                self.conn = None;
            }
            Signal::Kicked(reason) | Signal::Disconnected(reason) => {
                if self.screen == Screen::Main || self.pending.is_some() || self.conn.is_some() {
                    self.cert_warning = reason.contains("SECURITY WARNING");
                    let text = if self.cert_warning {
                        format!("{reason}\nPress F3 to trust the new certificate and log in.")
                    } else {
                        reason
                    };
                    self.form_message = Some((text, true));
                }
                self.pending = None;
                self.conn = None;
                self.rx = None;
                if self.screen == Screen::Main {
                    self.screen = Screen::Login;
                }
            }
            Signal::IncomingMessage { from } => {
                if self.current.is_none() {
                    self.select_peer(from);
                }
            }
            Signal::AuthRequest { from } => {
                let msg = self
                    .model
                    .auth_requests
                    .iter()
                    .find(|r| r.from.uin == from)
                    .map(|r| r.message.clone())
                    .unwrap_or_default();
                self.notify(Notice::Info(format!(
                    "{} ({from}) asks for authorization{}. Reply with /auth {from} yes|no",
                    self.model.display_name(from),
                    if msg.is_empty() { String::new() } else { format!(": \"{msg}\"") }
                )));
            }
            Signal::FileOffer { transfer_id, from } => {
                if self.current.is_none() {
                    self.select_peer(from);
                }
                self.notify(Notice::Info(format!(
                    "File offer #{transfer_id} from {}: /accept {transfer_id} or /reject {transfer_id}",
                    self.model.display_name(from)
                )));
            }
            Signal::UserInfo(uin) => {
                if let Some(info) = self.model.user_info.get(&uin).cloned() {
                    self.show_user_info(&info);
                }
            }
            Signal::SearchResults => self.show_search_results(),
            Signal::ContactOnline(uin) => {
                self.notify(Notice::Info(format!("{} is online", self.model.display_name(uin))));
            }
            Signal::AuthReply { .. }
            | Signal::ProfileUpdated
            | Signal::PasswordChanged => {}
        }
    }

    // ---- contact list -----------------------------------------------------

    /// Rows of the contact list: contacts first, then strangers.
    pub fn rows(&self) -> Vec<Uin> {
        let mut v: Vec<Uin> = self.model.contacts_sorted().iter().map(|c| c.uin).collect();
        v.extend(self.model.strangers());
        v
    }

    fn select_peer(&mut self, uin: Uin) {
        self.model.chat(uin);
        if let Some(i) = self.rows().iter().position(|u| *u == uin) {
            self.selected = i;
        }
        self.open(uin);
    }

    fn open(&mut self, uin: Uin) {
        if self.current != Some(uin) {
            if let Some(prev) = self.current {
                if let Some(m) = self.model.typing_changed(prev, false) {
                    self.send(m);
                }
            }
            self.scroll = 0;
        }
        self.current = Some(uin);
        if let Some(req) = self.model.open_chat(uin) {
            self.send(req);
        }
    }

    // ---- keys ---------------------------------------------------------------

    pub fn on_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('q')) {
            self.quit = true;
            return;
        }
        match self.screen {
            Screen::Login | Screen::Register => self.on_form_key(key),
            Screen::Main => self.on_main_key(key),
        }
    }

    fn on_form_key(&mut self, key: KeyEvent) {
        let register = self.screen == Screen::Register;
        let form = if register {
            &mut self.register
        } else {
            &mut self.login
        };
        match key.code {
            KeyCode::Esc => {
                if register {
                    self.screen = Screen::Login;
                    self.form_message = None;
                } else {
                    self.quit = true;
                }
            }
            KeyCode::Tab | KeyCode::Down => form.next(),
            KeyCode::BackTab | KeyCode::Up => form.prev(),
            KeyCode::Left => form.toggle(-1),
            KeyCode::Right => form.toggle(1),
            KeyCode::Backspace => form.backspace(),
            KeyCode::Char(' ') if !form.fields[form.focus].is_editable_text() => form.toggle(1),
            KeyCode::Char(c) => form.type_char(c),
            KeyCode::F(2) => {
                self.form_message = None;
                if register {
                    self.screen = Screen::Login;
                } else {
                    let (server, tls) = (self.login.get("Server").to_string(), self.login.checked("TLS"));
                    self.register.set("Server", server);
                    self.register.set_checked("TLS", tls);
                    self.register.focus_label("Nickname");
                    self.screen = Screen::Register;
                }
            }
            KeyCode::F(3) if self.cert_warning => {
                self.trust_new_cert = true;
                self.cert_warning = false;
                self.submit_form();
            }
            KeyCode::Enter => self.submit_form(),
            _ => {}
        }
    }

    fn submit_form(&mut self) {
        if self.screen == Screen::Register {
            let f = &self.register;
            let nickname = f.get("Nickname").trim().to_string();
            if nickname.is_empty() {
                self.form_message = Some(("Choose a nickname".into(), true));
                return;
            }
            if f.get("Password") != f.get("Confirm") {
                self.form_message = Some(("Passwords do not match".into(), true));
                return;
            }
            let action = PendingAction::Register {
                password: f.get("Password").to_string(),
                nickname,
                first_name: f.get("First name").trim().to_string(),
                last_name: f.get("Last name").trim().to_string(),
                email: f.get("E-mail").trim().to_string(),
            };
            let (server, tls) = (f.get("Server").trim().to_string(), f.checked("TLS"));
            self.connect(server, tls, action);
            return;
        }

        let f = &self.login;
        let Ok(uin) = f.get("UIN").trim().parse::<Uin>() else {
            self.form_message = Some(("Enter your UIN (a number). New user? Press F2.".into(), true));
            return;
        };
        let password = f.get("Password").to_string();
        let status = f.status_of("Status");
        let save = f.checked("Save password");
        let (server, tls) = (f.get("Server").trim().to_string(), f.checked("TLS"));
        let cfg = &mut self.profile.config;
        cfg.uin = Some(uin);
        cfg.save_password = save;
        cfg.password = save.then(|| password.clone());
        cfg.initial_status = status;
        cfg.server = server.clone();
        cfg.tls = tls;
        self.save_profile();
        self.connect(
            server,
            tls,
            PendingAction::Login {
                uin,
                password,
                status,
            },
        );
    }

    fn on_main_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            if self.overlay.is_some() {
                self.overlay = None;
            } else {
                self.focus = Focus::Contacts;
            }
            return;
        }
        if key.code == KeyCode::F(1) {
            self.show_help();
            return;
        }
        match key.code {
            KeyCode::PageUp => {
                self.scroll += 10;
                if let Some(peer) = self.current {
                    // Reaching the top loads older history.
                    if let Some(req) = self.model.load_older(peer) {
                        self.send(req);
                    }
                }
                return;
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_sub(10);
                return;
            }
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Focus::Contacts => Focus::Input,
                    Focus::Input => Focus::Contacts,
                };
                return;
            }
            _ => {}
        }
        match self.focus {
            Focus::Contacts => self.on_contacts_key(key),
            Focus::Input => self.on_input_key(key),
        }
    }

    fn on_contacts_key(&mut self, key: KeyEvent) {
        let rows = self.rows();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                if self.selected + 1 < rows.len() {
                    self.selected += 1;
                }
            }
            KeyCode::Enter | KeyCode::Right => {
                if let Some(uin) = rows.get(self.selected).copied() {
                    self.open(uin);
                    self.focus = Focus::Input;
                }
            }
            KeyCode::Char('/') => {
                self.focus = Focus::Input;
                self.input = "/".into();
                self.cursor = 1;
            }
            KeyCode::Char('i') => {
                if let Some(uin) = rows.get(self.selected).copied() {
                    self.send(ClientMsg::GetUserInfo { uin });
                }
            }
            KeyCode::Char('a') => self.show_auth_requests(),
            KeyCode::Char('t') => self.show_transfers(),
            KeyCode::Char('q') => self.quit = true,
            _ => {}
        }
    }

    fn on_input_key(&mut self, key: KeyEvent) {
        let len = self.input.chars().count();
        match key.code {
            KeyCode::Enter => {
                let text = std::mem::take(&mut self.input);
                self.cursor = 0;
                self.submit_input(text);
            }
            KeyCode::Char(c) => {
                let at = byte_index(&self.input, self.cursor);
                self.input.insert(at, c);
                self.cursor += 1;
            }
            KeyCode::Backspace if self.cursor > 0 => {
                let at = byte_index(&self.input, self.cursor - 1);
                self.input.remove(at);
                self.cursor -= 1;
            }
            KeyCode::Delete if self.cursor < len => {
                let at = byte_index(&self.input, self.cursor);
                self.input.remove(at);
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(len),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = len,
            KeyCode::Up if self.input.is_empty() => self.scroll += 1,
            KeyCode::Down if self.input.is_empty() => self.scroll = self.scroll.saturating_sub(1),
            _ => {}
        }
        if let Some(peer) = self.current {
            let typing = !self.input.is_empty() && !self.input.starts_with('/');
            if let Some(m) = self.model.typing_changed(peer, typing) {
                self.send(m);
            }
        }
    }

    fn submit_input(&mut self, text: String) {
        if let Some(cmd) = text.strip_prefix('/') {
            self.run_command(cmd.trim());
            return;
        }
        let Some(peer) = self.current else {
            self.notify(Notice::Error(
                "Select a contact first (Tab, arrows, Enter) or use /msg <uin>".into(),
            ));
            return;
        };
        if let Some(msg) = self.model.compose_message(peer, &text) {
            self.scroll = 0;
            self.send(msg);
        }
    }

    // ---- commands -------------------------------------------------------------

    fn target(&self, arg: Option<&str>) -> Option<Uin> {
        match arg {
            Some(a) => a.parse().ok(),
            None => self.current,
        }
    }

    fn run_command(&mut self, line: &str) {
        let mut parts = line.splitn(2, ' ');
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        let rest = parts.next().unwrap_or("").trim();
        let mut words = rest.split_whitespace();
        let err = |app: &mut App, m: &str| app.notify(Notice::Error(m.to_string()));

        match cmd.as_str() {
            "help" | "h" | "?" => self.show_help(),
            "quit" | "exit" | "q" => self.quit = true,
            "logout" | "disconnect" => {
                self.conn = None;
                self.form_message = Some(("Logged out".into(), false));
            }
            "status" | "st" => {
                let Some(status) = words.next().and_then(Status::parse) else {
                    return err(self, "Usage: /status online|ffc|away|na|occupied|dnd|invisible [away message]");
                };
                if status == Status::Offline {
                    return err(self, "Use /logout to go offline");
                }
                let custom: String = rest.split_once(' ').map_or("", |x| x.1).trim().to_string();
                if !custom.is_empty() {
                    self.profile.config.away_message = custom.clone();
                    self.save_profile();
                }
                let away = status
                    .is_away_like()
                    .then(|| self.profile.config.away_message.clone());
                let msg = self.model.set_status(status, away);
                self.send(msg);
            }
            "msg" | "m" | "open" => {
                let Some(uin) = words.next().and_then(|w| w.parse::<Uin>().ok()) else {
                    return err(self, "Usage: /msg <uin> [text]");
                };
                self.select_peer(uin);
                self.focus = Focus::Input;
                let text = rest.split_once(' ').map_or("", |x| x.1).trim();
                if !text.is_empty() {
                    if let Some(m) = self.model.compose_message(uin, text) {
                        self.send(m);
                    }
                }
            }
            "add" => {
                let Some(uin) = self.target(words.next()) else {
                    return err(self, "Usage: /add <uin> [authorization request message]");
                };
                let message = rest.split_once(' ').map_or("", |x| x.1).trim().to_string();
                self.send(ClientMsg::AddContact {
                    uin,
                    request_message: if message.is_empty() {
                        "Please authorize me to add you to my contact list.".into()
                    } else {
                        message
                    },
                });
            }
            "remove" | "del" => {
                let Some(uin) = self.target(words.next()) else {
                    return err(self, "Usage: /remove <uin>");
                };
                self.send(ClientMsg::RemoveContact { uin });
            }
            "auth" => {
                let (Some(uin), Some(answer)) = (
                    words.next().and_then(|w| w.parse::<Uin>().ok()),
                    words.next(),
                ) else {
                    return self.show_auth_requests();
                };
                let grant = matches!(answer, "yes" | "y" | "grant" | "ok" | "sim" | "s");
                let message: Vec<&str> = words.collect();
                let msg = self.model.answer_auth(uin, grant, &message.join(" "));
                self.send(msg);
            }
            "auths" | "requests" => self.show_auth_requests(),
            "search" | "find" => {
                let online_only = rest.starts_with("-o ") || rest == "-o";
                let text = rest.trim_start_matches("-o").trim();
                let query = match text.parse::<Uin>() {
                    Ok(uin) => SearchQuery {
                        uin: Some(uin),
                        text: None,
                        online_only,
                    },
                    Err(_) => SearchQuery {
                        uin: None,
                        text: Some(text.to_string()),
                        online_only,
                    },
                };
                self.send(ClientMsg::Search { query });
            }
            "info" | "whois" => {
                let Some(uin) = self.target(words.next()).or(self.model.my_uin()) else {
                    return;
                };
                self.send(ClientMsg::GetUserInfo { uin });
            }
            "profile" => self.profile_command(rest),
            "passwd" | "password" => {
                let (Some(old), Some(new)) = (words.next(), words.next()) else {
                    return err(self, "Usage: /passwd <current> <new>");
                };
                self.send(ClientMsg::ChangePassword {
                    old_password: old.into(),
                    new_password: new.into(),
                });
            }
            "send" | "file" => {
                let Some(peer) = self.current else {
                    return err(self, "Open a conversation first");
                };
                if rest.is_empty() {
                    return err(self, "Usage: /send <path to file>");
                }
                let path = expand_home(rest.trim_matches('"'));
                self.command(Command::SendFile { to: peer, path });
            }
            "accept" | "reject" | "cancel" => {
                let id = words.next().and_then(|w| w.parse::<u64>().ok()).or_else(|| {
                    self.model
                        .transfers
                        .values()
                        .rev()
                        .find(|t| t.incoming && t.state == TransferState::Offered)
                        .map(|t| t.id)
                });
                let Some(transfer_id) = id else {
                    return err(self, "No such transfer (see /transfers)");
                };
                let c = match cmd.as_str() {
                    "accept" => Command::AcceptFile { transfer_id },
                    "reject" => Command::RejectFile { transfer_id },
                    _ => Command::CancelFile { transfer_id },
                };
                self.command(c);
            }
            "transfers" | "files" => self.show_transfers(),
            "history" | "older" => {
                if let Some(peer) = self.current {
                    match self.model.load_older(peer) {
                        Some(req) => self.send(req),
                        None => self.notify(Notice::Info("No older messages".into())),
                    }
                }
            }
            "sound" | "sounds" => {
                let on = !matches!(words.next(), Some("off") | Some("0") | Some("no"));
                self.profile.config.sounds = on;
                sound::set_enabled(on);
                self.save_profile();
                self.notify(Notice::Info(format!("Sounds {}", if on { "on" } else { "off" })));
            }
            "" => {}
            other => err(self, &format!("Unknown command /{other}. Try /help")),
        }
    }

    fn profile_command(&mut self, rest: &str) {
        let Some(me) = self.model.me.clone() else { return };
        if rest.is_empty() {
            self.show_user_info(&me);
            return;
        }
        let mut p = ProfileUpdate::from(&me);
        let (field, value) = rest.split_once(' ').unwrap_or((rest, ""));
        let value = value.trim().to_string();
        match field {
            "nick" | "nickname" => p.nickname = value,
            "first" => p.first_name = value,
            "last" => p.last_name = value,
            "email" => p.email = value,
            "city" => p.city = value,
            "country" => p.country = value,
            "about" => p.about = value,
            "age" => p.age = value.parse().ok(),
            "gender" => {
                p.gender = match value.as_str() {
                    "f" | "female" => Some(Gender::Female),
                    "m" | "male" => Some(Gender::Male),
                    "o" | "other" => Some(Gender::Other),
                    _ => None,
                }
            }
            "auth" => p.require_auth = !matches!(value.as_str(), "off" | "no" | "0"),
            _ => {
                self.notify(Notice::Error(
                    "Usage: /profile nick|first|last|email|age|gender|city|country|about|auth <value>".into(),
                ));
                return;
            }
        }
        self.send(ClientMsg::UpdateProfile { profile: p });
    }

    // ---- overlays -------------------------------------------------------------

    fn show_help(&mut self) {
        let lines = [
            "Keys: Tab switch contacts/input · ↑↓ select · Enter open/send · Esc back",
            "      PgUp/PgDn scroll (PgUp loads older history) · F1 help · Ctrl+C quit",
            "      In contact list: i info · a auth requests · t transfers · / command",
            "",
            "/msg <uin> [text]        open a conversation (also with non-contacts)",
            "/add <uin> [message]     add contact (asks for authorization if needed)",
            "/remove [uin]            remove contact",
            "/auth <uin> yes|no [msg] answer an authorization request  (/auths: list)",
            "/search [-o] <text|uin>  find users by nickname, name, e-mail or UIN",
            "/info [uin]              show user details",
            "/status <s> [away msg]   online, ffc, away, na, occupied, dnd, invisible",
            "/send <path>             send a file to the current contact",
            "/accept|/reject [id]     answer a file offer   /cancel <id>   /transfers",
            "/history                 load older messages",
            "/profile [field value]   view/edit your details (nick, first, last, email,",
            "                         age, gender, city, country, about, auth on|off)",
            "/passwd <old> <new>      change password",
            "/sound on|off · /logout · /quit",
        ];
        self.overlay = Some(Overlay {
            title: "Help".into(),
            lines: lines.iter().map(|s| s.to_string()).collect(),
        });
    }

    fn show_auth_requests(&mut self) {
        let mut lines: Vec<String> = self
            .model
            .auth_requests
            .iter()
            .map(|r| {
                format!(
                    "{} ({}): {}   → /auth {} yes|no",
                    r.from.nickname,
                    r.from.uin,
                    if r.message.is_empty() { "-" } else { &r.message },
                    r.from.uin
                )
            })
            .collect();
        if lines.is_empty() {
            lines.push("No pending authorization requests.".into());
        }
        self.overlay = Some(Overlay {
            title: "Authorization requests".into(),
            lines,
        });
    }

    fn show_transfers(&mut self) {
        let mut lines: Vec<String> = self
            .model
            .transfers
            .values()
            .rev()
            .map(|t| {
                let dir = if t.incoming { "from" } else { "to" };
                let state = match &t.state {
                    TransferState::Offered if t.incoming => "offered: /accept or /reject".to_string(),
                    TransferState::Offered => "waiting for acceptance".to_string(),
                    TransferState::Active => format!(
                        "{:3.0}% ({} / {})",
                        t.fraction() * 100.0,
                        format_size(t.bytes),
                        format_size(t.size)
                    ),
                    TransferState::Completed => match &t.path {
                        Some(p) if t.incoming => format!("done → {}", p.display()),
                        _ => "done".into(),
                    },
                    TransferState::Rejected => "declined".into(),
                    TransferState::Failed(r) => format!("failed: {r}"),
                };
                format!(
                    "#{} {} {} {} \"{}\" ({}) {}",
                    t.id,
                    if t.incoming { "⇩" } else { "⇧" },
                    dir,
                    self.model.display_name(t.peer),
                    t.file_name,
                    format_size(t.size),
                    state
                )
            })
            .collect();
        if lines.is_empty() {
            lines.push("No file transfers yet. Use /send <path> in a conversation.".into());
        }
        self.overlay = Some(Overlay {
            title: "File transfers".into(),
            lines,
        });
    }

    fn show_search_results(&mut self) {
        let results = self.model.search_results.clone().unwrap_or_default();
        let mut lines: Vec<String> = results
            .iter()
            .map(|r| {
                format!(
                    "{:>8}  {:<16} {:<24} {:<24} {}{}",
                    r.uin,
                    r.nickname,
                    format!("{} {}", r.first_name, r.last_name).trim(),
                    r.email,
                    if r.online { "online" } else { "offline" },
                    if r.require_auth { " · auth" } else { "" }
                )
            })
            .collect();
        if lines.is_empty() {
            lines.push("Nobody found.".into());
        } else {
            lines.insert(0, "Use /add <uin> to add someone or /msg <uin> to write to them.".into());
            lines.insert(1, String::new());
        }
        self.overlay = Some(Overlay {
            title: format!("Search results ({})", results.len()),
            lines,
        });
    }

    fn show_user_info(&mut self, u: &UserInfo) {
        let mut lines = vec![
            format!("UIN:       {}", u.uin),
            format!("Nickname:  {}", u.nickname),
            format!("Name:      {}", u.full_name()),
            format!("E-mail:    {}", u.email),
            format!("Age:       {}", u.age.map(|a| a.to_string()).unwrap_or_default()),
            format!("Gender:    {}", u.gender.map(|g| g.label()).unwrap_or("")),
            format!("City:      {}", u.city),
            format!("Country:   {}", u.country),
            format!(
                "Requires authorization: {}",
                if u.require_auth { "yes" } else { "no" }
            ),
        ];
        if let Some(c) = self.model.contacts.get(&u.uin) {
            lines.push(format!("Status:    {}", c.status));
            if let Some(a) = &c.away_message {
                lines.push(format!("Away msg:  {a}"));
            }
        }
        if !u.about.is_empty() {
            lines.push(String::new());
            lines.push("About:".into());
            lines.extend(u.about.lines().map(|l| format!("  {l}")));
        }
        self.overlay = Some(Overlay {
            title: format!("User details: {}", u.nickname),
            lines,
        });
    }

    pub fn is_connecting(&self) -> bool {
        matches!(self.model.phase, Phase::Connecting | Phase::Connected) && self.conn.is_some()
    }
}

fn byte_index(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map_or(s.len(), |(i, _)| i)
}

fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(p)
}
