//! Application state, event pump and the main (contact list) window.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, RichText, Sense, Vec2};
use icq_client::config::Profile;
use icq_client::model::{Notice, Phase};
use icq_client::protocol::{ClientMsg, ProfileUpdate, Status, Uin, PROTOCOL_VERSION};
use icq_client::{sound, ClientEvent, Command, Connection, Model, Signal};

use crate::chat::ChatWindow;
use crate::dialogs::{AwayDialog, ProfileEditor, SearchState};
use crate::login::{LoginForm, RegisterForm};
use crate::widgets;
use crate::Args;

/// (uin, nickname, status, authorized, away message) of a contact-list row.
type RowData = (Uin, String, Status, bool, Option<String>);

const TOAST_TTL: Duration = Duration::from_secs(6);

/// What to send once the connection is up.
pub enum Pending {
    Login {
        uin: Uin,
        password: String,
        status: Status,
    },
    Register(ClientMsg),
}

pub struct Toast {
    pub notice: Notice,
    pub at: Instant,
}

pub struct App {
    pub ctx: egui::Context,
    pub profile: Profile,
    pub model: Model,
    conn: Option<Connection>,
    rx: Option<Receiver<ClientEvent>>,
    pending: Option<Pending>,
    /// The current disconnect was requested by the user (or is expected).
    quiet_disconnect: bool,

    pub login: LoginForm,
    pub register: RegisterForm,
    pub show_register: bool,
    pub login_error: Option<String>,

    pub chats: BTreeMap<Uin, ChatWindow>,
    pub search: SearchState,
    pub show_search: bool,
    pub show_transfers: bool,
    pub show_auth: bool,
    pub profile_editor: Option<ProfileEditor>,
    /// Profiles the user asked to see (window open when info arrives).
    pub requested_profiles: HashSet<Uin>,
    pub profile_windows: BTreeSet<Uin>,
    pub away_dialog: Option<AwayDialog>,
    /// Incoming file offers already answered (avoid double clicks).
    pub answered_offers: HashSet<u64>,
    pub auth_replies: BTreeMap<Uin, String>,
    pub toasts: Vec<Toast>,
    open_chat_after_login: Option<Uin>,
    started: Instant,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, profile: Profile, args: Args) -> App {
        let ctx = cc.egui_ctx.clone();
        setup_style(&ctx);
        sound::set_enabled(profile.config.sounds);
        let login = LoginForm::from_config(&profile.config);
        let mut app = App {
            ctx,
            model: Model::new(),
            conn: None,
            rx: None,
            pending: None,
            quiet_disconnect: false,
            login,
            register: RegisterForm::default(),
            show_register: false,
            login_error: None,
            chats: BTreeMap::new(),
            search: SearchState::default(),
            show_search: false,
            show_transfers: false,
            show_auth: false,
            profile_editor: None,
            requested_profiles: HashSet::new(),
            profile_windows: BTreeSet::new(),
            away_dialog: None,
            answered_offers: HashSet::new(),
            auth_replies: BTreeMap::new(),
            toasts: Vec::new(),
            open_chat_after_login: args.open_chat,
            started: Instant::now(),
            profile,
        };
        if args.auto_login && app.login.uin_valid() && !app.login.password.is_empty() {
            app.start_login();
        }
        app
    }

    // ---- connection management -------------------------------------------

    fn connect(&mut self, pending: Pending) {
        self.conn = None;
        self.rx = None;
        self.quiet_disconnect = false;
        self.login_error = None;
        self.model.begin_connecting();
        self.chats.clear();
        self.answered_offers.clear();
        self.profile_windows.clear();
        self.requested_profiles.clear();
        self.profile_editor = None;
        self.away_dialog = None;
        let ctx = self.ctx.clone();
        let (conn, rx) = Connection::start(
            self.profile.connect_options(self.login.trust_new_cert),
            move || ctx.request_repaint(),
        );
        self.conn = Some(conn);
        self.rx = Some(rx);
        self.pending = Some(pending);
    }

    pub fn start_login(&mut self) {
        let Some(uin) = self.login.uin() else {
            self.login_error = Some("Enter your UIN (a number)".into());
            return;
        };
        if self.login.password.is_empty() {
            self.login_error = Some("Enter your password".into());
            return;
        }
        self.login.apply_to(&mut self.profile.config);
        self.save_config();
        self.connect(Pending::Login {
            uin,
            password: self.login.password.clone(),
            status: self.login.status,
        });
    }

    pub fn start_register(&mut self, msg: ClientMsg) {
        self.login.apply_to(&mut self.profile.config);
        self.save_config();
        self.register.error = None;
        self.connect(Pending::Register(msg));
    }

    pub fn disconnect(&mut self) {
        self.quiet_disconnect = true;
        self.conn = None; // dropping sends Disconnect; rx gets the final event
    }

    pub fn cancel_connecting(&mut self) {
        self.disconnect();
        self.pending = None;
    }

    pub fn send(&self, msg: ClientMsg) {
        if let Some(c) = &self.conn {
            c.send(msg);
        }
    }

    pub fn command(&self, cmd: Command) {
        if let Some(c) = &self.conn {
            c.command(cmd);
        }
    }

    pub fn save_config(&mut self) {
        if let Err(e) = self.profile.save() {
            self.toast(Notice::Error(format!("Cannot save settings: {e:#}")));
        }
    }

    pub fn toast(&mut self, notice: Notice) {
        self.toasts.push(Toast {
            notice,
            at: Instant::now(),
        });
    }

    pub fn is_connecting(&self) -> bool {
        matches!(self.model.phase, Phase::Connecting | Phase::Connected)
    }

    // ---- events ----------------------------------------------------------

    fn pump(&mut self) {
        let mut events = Vec::new();
        if let Some(rx) = &self.rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }
        for ev in events {
            let last = matches!(ev, ClientEvent::Disconnected { .. });
            let signals = self.model.apply(ev);
            for s in signals {
                self.on_signal(s);
            }
            if last {
                self.rx = None;
                self.conn = None;
            }
        }
        for n in self.model.take_notices() {
            self.toast(n);
        }
    }

    fn on_signal(&mut self, s: Signal) {
        match s {
            Signal::Sound(kind) => {
                if self.profile.config.sounds {
                    sound::play(kind);
                }
            }
            Signal::Connected => match self.pending.take() {
                Some(Pending::Login {
                    uin,
                    password,
                    status,
                }) => self.send(ClientMsg::Login {
                    uin,
                    password,
                    status,
                    protocol_version: PROTOCOL_VERSION,
                }),
                Some(Pending::Register(msg)) => self.send(msg),
                None => self.disconnect(),
            },
            Signal::LoggedIn => {
                self.login_error = None;
                self.login.trust_new_cert = false;
                if let Some(uin) = self.model.my_uin() {
                    self.profile.config.uin = Some(uin);
                }
                self.save_config();
                let status = self.model.status;
                if status.is_away_like() {
                    let msg = self
                        .model
                        .set_status(status, Some(self.profile.config.away_message.clone()));
                    self.send(msg);
                }
                if let Some(peer) = self.open_chat_after_login.take() {
                    self.open_chat(peer);
                }
                if let Some(me) = &self.model.me {
                    let title = format!("ICQ Clone - {} ({})", me.nickname, me.uin);
                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
                }
            }
            Signal::LoginFailed(reason) => {
                self.login_error = Some(reason);
                self.disconnect();
            }
            Signal::Registered(uin) => {
                self.register.registered = Some(uin);
                self.login.uin_text = uin.to_string();
                self.login.password = self.register.password.clone();
                self.login.apply_to(&mut self.profile.config);
                self.save_config();
                self.disconnect();
            }
            Signal::RegisterFailed(reason) => {
                self.register.error = Some(reason);
                self.disconnect();
            }
            Signal::Kicked(reason) => {
                self.login_error = Some(reason);
                self.quiet_disconnect = true;
            }
            Signal::Disconnected(reason) => {
                if !self.quiet_disconnect {
                    if self.show_register {
                        self.register.error = Some(reason.clone());
                    } else {
                        self.login_error = Some(reason.clone());
                    }
                }
                if reason.contains("SECURITY WARNING") {
                    self.login.show_trust = true;
                }
                self.pending = None;
                self.ctx
                    .send_viewport_cmd(egui::ViewportCommand::Title("ICQ Clone".into()));
            }
            Signal::IncomingMessage { from } => {
                let open = self.chats.get(&from).is_some_and(|c| c.open);
                if !open {
                    let name = self.model.display_name(from);
                    self.toast(Notice::Info(format!("New message from {name}")));
                }
            }
            Signal::AuthRequest { .. } => self.show_auth = true,
            Signal::UserInfo(uin) => {
                if self.requested_profiles.remove(&uin) {
                    self.profile_windows.insert(uin);
                }
            }
            Signal::FileOffer { .. }
            | Signal::AuthReply { .. }
            | Signal::SearchResults
            | Signal::ProfileUpdated
            | Signal::PasswordChanged
            | Signal::ContactOnline(_) => {}
        }
    }

    // ---- actions used by windows ------------------------------------------

    pub fn open_chat(&mut self, peer: Uin) {
        let w = self.chats.entry(peer).or_insert_with(ChatWindow::new);
        w.open = true;
        w.focus_input = true;
        w.bring_to_front = true;
        if let Some(req) = self.model.open_chat(peer) {
            self.send(req);
        }
    }

    pub fn request_profile(&mut self, uin: Uin) {
        self.requested_profiles.insert(uin);
        self.send(ClientMsg::GetUserInfo { uin });
    }

    pub fn choose_status(&mut self, status: Status) {
        if status.is_away_like() {
            self.away_dialog = Some(AwayDialog {
                status,
                text: self
                    .model
                    .away_message
                    .clone()
                    .unwrap_or_else(|| self.profile.config.away_message.clone()),
            });
        } else {
            let msg = self.model.set_status(status, None);
            self.send(msg);
        }
    }

    pub fn open_profile_editor(&mut self) {
        if let Some(me) = &self.model.me {
            self.profile_editor = Some(ProfileEditor::new(ProfileUpdate::from(me)));
        }
    }

    // ---- main window ------------------------------------------------------

    fn main_ui(&mut self, ui: &mut egui::Ui) {
        egui::Panel::right("contact_list")
            .resizable(true)
            .default_size(250.0)
            .size_range(200.0..=420.0)
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(244, 246, 250))
                    .inner_margin(egui::Margin::same(6)),
            )
            .show(ui, |ui| self.contact_panel(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Color32::from_rgb(218, 226, 236)))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                widgets::paint_logo(ui.painter(), rect.center() - Vec2::Y * 30.0, 90.0);
                ui.painter().text(
                    rect.center() + Vec2::Y * 40.0,
                    egui::Align2::CENTER_CENTER,
                    "Double-click a contact to start a conversation",
                    egui::FontId::proportional(15.0),
                    Color32::from_rgb(90, 100, 120),
                );
                if !self.model.motd.is_empty() {
                    ui.painter().text(
                        rect.center() + Vec2::Y * 64.0,
                        egui::Align2::CENTER_CENTER,
                        &self.model.motd,
                        egui::FontId::proportional(13.0),
                        Color32::from_rgb(110, 120, 140),
                    );
                }
            });
    }

    fn contact_panel(&mut self, ui: &mut egui::Ui) {
        // Header
        let me = self.model.me.clone().unwrap_or_default();
        ui.horizontal(|ui| {
            widgets::logo(ui, 30.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(&me.nickname).strong().size(15.0));
                ui.label(
                    RichText::new(format!("UIN {}", me.uin))
                        .small()
                        .color(widgets::SYSTEM),
                );
            });
        });
        ui.separator();

        // Bottom bar (laid out first so the list gets the remaining space)
        egui::Panel::bottom("contact_bottom")
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 4)))
            .show(ui, |ui| self.bottom_bar(ui));

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| self.contact_list(ui));
    }

    fn contact_list(&mut self, ui: &mut egui::Ui) {
        let contacts: Vec<_> = self.model.contacts_sorted().into_iter().cloned().collect();
        let (online, offline): (Vec<_>, Vec<_>) =
            contacts.into_iter().partition(|c| c.status.is_online());
        let strangers = self.model.strangers();
        let blink = (self.started.elapsed().as_millis() / 500).is_multiple_of(2);

        if online.is_empty() && offline.is_empty() && strangers.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Your contact list is empty.").color(widgets::SYSTEM));
                if ui.button("Find / Add users…").clicked() {
                    self.show_search = true;
                }
            });
        }

        let mut groups: Vec<(&str, Vec<RowData>)> = vec![];
        groups.push((
            "Online",
            online
                .iter()
                .map(|c| (c.uin, c.nickname.clone(), c.status, c.authorized, c.away_message.clone()))
                .collect(),
        ));
        groups.push((
            "Offline",
            offline
                .iter()
                .map(|c| (c.uin, c.nickname.clone(), c.status, c.authorized, None))
                .collect(),
        ));
        if !strangers.is_empty() {
            groups.push((
                "Not in list",
                strangers
                    .iter()
                    .map(|u| (*u, self.model.display_name(*u), Status::Offline, true, None))
                    .collect(),
            ));
        }

        for (title, entries) in groups {
            if entries.is_empty() && title == "Not in list" {
                continue;
            }
            egui::CollapsingHeader::new(
                RichText::new(format!("{title} ({})", entries.len()))
                    .strong()
                    .color(widgets::ACCENT),
            )
            .id_salt(title)
            .default_open(true)
            .show(ui, |ui| {
                for (uin, nick, status, authorized, away) in entries {
                    self.contact_row(ui, uin, &nick, status, authorized, away, blink);
                }
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn contact_row(
        &mut self,
        ui: &mut egui::Ui,
        uin: Uin,
        nick: &str,
        status: Status,
        authorized: bool,
        away: Option<String>,
        blink: bool,
    ) {
        let unread = self.model.unread(uin);
        let height = 22.0;
        let (rect, resp) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), height),
            Sense::click(),
        );
        let painter = ui.painter_at(rect);
        if resp.hovered() {
            painter.rect_filled(rect, 3.0, Color32::from_rgb(214, 226, 244));
        }
        let icon_center = Pos2::new(rect.left() + 12.0, rect.center().y);
        if unread > 0 {
            if blink {
                widgets::paint_envelope(&painter, icon_center, 15.0, widgets::INCOMING);
            } else {
                widgets::paint_status(&painter, icon_center, 14.0, status);
            }
        } else {
            widgets::paint_status(&painter, icon_center, 14.0, status);
        }
        let mut name = nick.to_string();
        if unread > 0 {
            name.push_str(&format!("  ({unread})"));
        }
        let color = if !authorized {
            Color32::from_rgb(140, 140, 140)
        } else if unread > 0 {
            widgets::INCOMING
        } else {
            Color32::from_rgb(25, 30, 45)
        };
        let font = if unread > 0 {
            egui::FontId::new(14.0, egui::FontFamily::Proportional)
        } else {
            egui::FontId::proportional(14.0)
        };
        painter.text(
            Pos2::new(rect.left() + 26.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            name,
            font,
            color,
        );
        if !authorized {
            painter.text(
                Pos2::new(rect.right() - 4.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                "awaiting auth",
                egui::FontId::proportional(10.0),
                Color32::from_rgb(160, 120, 60),
            );
        }

        let mut tip = format!("{nick}\nUIN {uin}\n{}", status.label());
        if !authorized {
            tip.push_str("\nWaiting for authorization");
        }
        if let Some(a) = &away {
            tip.push_str(&format!("\n\"{a}\""));
        }
        let resp = resp.on_hover_text(tip);
        if resp.double_clicked() {
            self.open_chat(uin);
        }
        resp.context_menu(|ui| {
            if ui.button("Send message").clicked() {
                self.open_chat(uin);
                ui.close();
            }
            if ui.button("User info").clicked() {
                self.request_profile(uin);
                ui.close();
            }
            if self.model.contacts.contains_key(&uin) {
                if !authorized && ui.button("Re-send authorization request").clicked() {
                    self.send(ClientMsg::AddContact {
                        uin,
                        request_message: String::new(),
                    });
                    ui.close();
                }
                if ui.button("Remove from list").clicked() {
                    self.send(ClientMsg::RemoveContact { uin });
                    ui.close();
                }
            } else if ui.button("Add to list").clicked() {
                self.send(ClientMsg::AddContact {
                    uin,
                    request_message: String::new(),
                });
                ui.close();
            }
        });
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.horizontal(|ui| {
            let auth_count = self.model.auth_requests.len();
            let menu_label = if auth_count > 0 {
                format!("Menu ({auth_count})")
            } else {
                "Menu".to_string()
            };
            ui.menu_button(menu_label, |ui| {
                if ui.button("Find / Add users…").clicked() {
                    self.show_search = true;
                    ui.close();
                }
                let auth = format!("Authorization requests ({auth_count})");
                if ui.button(auth).clicked() {
                    self.show_auth = true;
                    ui.close();
                }
                if ui.button("File transfers…").clicked() {
                    self.show_transfers = true;
                    ui.close();
                }
                if ui.button("My profile…").clicked() {
                    self.open_profile_editor();
                    ui.close();
                }
                ui.separator();
                let mut sounds = self.profile.config.sounds;
                if ui.checkbox(&mut sounds, "Sounds").changed() {
                    self.profile.config.sounds = sounds;
                    sound::set_enabled(sounds);
                    self.save_config();
                }
                ui.separator();
                if ui.button("Disconnect").clicked() {
                    self.disconnect();
                    ui.close();
                }
            });

            let current = self.model.status;
            widgets::status_icon(ui, current, 16.0);
            egui::ComboBox::from_id_salt("my_status")
                .selected_text(current.label())
                .width(110.0)
                .show_ui(ui, |ui| {
                    for s in Status::SELECTABLE {
                        ui.horizontal(|ui| {
                            widgets::status_icon(ui, s, 14.0);
                            if ui.selectable_label(s == current, s.label()).clicked() {
                                self.choose_status(s);
                                ui.close();
                            }
                        });
                    }
                });
        });
        if let Some(away) = self.model.away_message.clone() {
            let resp = ui.add(
                egui::Label::new(
                    RichText::new(format!("“{away}”"))
                        .italics()
                        .small()
                        .color(widgets::AUTOREPLY),
                )
                .truncate()
                .sense(Sense::click()),
            );
            if resp.on_hover_text("Click to edit your away message").clicked() {
                self.choose_status(self.model.status);
            }
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|t| t.at.elapsed() < TOAST_TTL);
        if self.toasts.is_empty() {
            return;
        }
        let shown: Vec<(usize, Notice)> = self
            .toasts
            .iter()
            .enumerate()
            .rev()
            .take(4)
            .map(|(i, t)| (i, t.notice.clone()))
            .collect();
        let mut dismiss = None;
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 8.0))
            .order(egui::Order::Foreground)
            .interactable(true)
            .show(ctx, |ui| {
                for (i, n) in shown {
                    let (text, fill, fg) = match &n {
                        Notice::Info(t) => (t, Color32::from_rgb(255, 250, 220), Color32::from_rgb(60, 50, 10)),
                        Notice::Error(t) => (t, Color32::from_rgb(255, 228, 228), widgets::ERROR),
                    };
                    let r = egui::Frame::new()
                        .fill(fill)
                        .stroke(egui::Stroke::new(1.0, fg.gamma_multiply(0.5)))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.set_max_width(420.0);
                            ui.label(RichText::new(text).color(fg));
                        });
                    if r.response.interact(Sense::click()).clicked() {
                        dismiss = Some(i);
                    }
                    ui.add_space(4.0);
                }
            });
        if let Some(i) = dismiss {
            self.toasts.remove(i);
        }
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    pub fn download_dir(&self) -> PathBuf {
        self.profile.download_dir()
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.pump();
        let ctx = ui.ctx().clone();

        if self.model.phase == Phase::LoggedIn {
            self.main_ui(ui);
            crate::chat::show_all(self, &ctx);
            crate::dialogs::show_all(self, &ctx);
            // Blinking envelopes and typing indicators need periodic repaints.
            ctx.request_repaint_after(Duration::from_millis(500));
        } else {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(Color32::from_rgb(218, 226, 236))
                        .inner_margin(egui::Margin::same(16)),
                )
                .show(ui, |ui| {
                    if self.show_register {
                        crate::login::register_ui(self, ui);
                    } else {
                        crate::login::login_ui(self, ui);
                    }
                });
        }
        self.toasts_ui(&ctx);
    }
}

fn setup_style(ctx: &egui::Context) {
    ctx.set_visuals(egui::Visuals::light());
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(6.0, 5.0);
        style.spacing.button_padding = Vec2::new(8.0, 3.0);
        style.visuals.window_corner_radius = egui::CornerRadius::same(6);
        style.visuals.selection.bg_fill = Color32::from_rgb(120, 160, 220);
    });
}
