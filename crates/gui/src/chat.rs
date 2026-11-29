//! Floating conversation windows.

use std::path::PathBuf;

use eframe::egui::{self, Color32, Key, Modifiers, RichText};
use icq_client::model::{format_time, LineKind};
use icq_client::protocol::{ClientMsg, Uin};
use icq_client::Command;

use crate::app::App;
use crate::widgets;

pub struct ChatWindow {
    pub open: bool,
    pub input: String,
    pub file_path: String,
    pub show_file_box: bool,
    pub focus_input: bool,
    pub bring_to_front: bool,
}

impl ChatWindow {
    pub fn new() -> ChatWindow {
        ChatWindow {
            open: true,
            input: String::new(),
            file_path: String::new(),
            show_file_box: false,
            focus_input: true,
            bring_to_front: true,
        }
    }
}

enum Action {
    Send(String),
    TypingChanged(bool),
    LoadOlder,
    UserInfo,
    AddContact,
    RemoveContact,
    SendFile(PathBuf),
    Closed,
}

pub fn show_all(app: &mut App, ctx: &egui::Context) {
    let dropped: Vec<PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .collect()
    });
    let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
    let pointer = ctx.input(|i| i.pointer.latest_pos());

    let peers: Vec<Uin> = app
        .chats
        .iter()
        .filter(|(_, w)| w.open)
        .map(|(p, _)| *p)
        .collect();
    let mut drop_target = None;
    for (n, peer) in peers.into_iter().enumerate() {
        let (actions, rect) = window(app, ctx, peer, n, hovering_files);
        if let (Some(rect), Some(p)) = (rect, pointer) {
            if rect.contains(p) {
                drop_target = Some(peer);
            }
        }
        for a in actions {
            apply(app, peer, a);
        }
    }
    if let Some(peer) = drop_target {
        for path in dropped {
            apply(app, peer, Action::SendFile(path));
        }
    }
}

fn apply(app: &mut App, peer: Uin, action: Action) {
    match action {
        Action::Send(text) => {
            if let Some(msg) = app.model.compose_message(peer, &text) {
                app.send(msg);
            }
        }
        Action::TypingChanged(has_text) => {
            if let Some(msg) = app.model.typing_changed(peer, has_text) {
                app.send(msg);
            }
        }
        Action::LoadOlder => {
            if let Some(msg) = app.model.load_older(peer) {
                app.send(msg);
            }
        }
        Action::UserInfo => app.request_profile(peer),
        Action::AddContact => app.send(ClientMsg::AddContact {
            uin: peer,
            request_message: String::new(),
        }),
        Action::RemoveContact => app.send(ClientMsg::RemoveContact { uin: peer }),
        Action::SendFile(path) => {
            app.command(Command::SendFile { to: peer, path });
            app.show_transfers = true;
        }
        Action::Closed => {
            if let Some(msg) = app.model.typing_changed(peer, false) {
                app.send(msg);
            }
        }
    }
}

fn window(
    app: &mut App,
    ctx: &egui::Context,
    peer: Uin,
    index: usize,
    hovering_files: bool,
) -> (Vec<Action>, Option<egui::Rect>) {
    let mut actions = Vec::new();
    let name = app.model.display_name(peer);
    let status = app.model.contact_status(peer);
    let contact = app.model.contacts.get(&peer).cloned();
    let typing = app.model.is_peer_typing(peer);
    let my_nick = app
        .model
        .me
        .as_ref()
        .map(|m| m.nickname.clone())
        .unwrap_or_default();
    let lines = app
        .model
        .chats
        .get(&peer)
        .map(|c| c.lines.clone())
        .unwrap_or_default();
    let has_more = app
        .model
        .chats
        .get(&peer)
        .is_some_and(|c| c.has_more_history);

    let Some(w) = app.chats.get_mut(&peer) else {
        return (actions, None);
    };
    let mut open = w.open;
    let id = egui::Id::unique(("chat", peer));
    if w.bring_to_front {
        w.bring_to_front = false;
        ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, id));
    }
    let offset = 24.0 * (index % 8) as f32;
    let resp = egui::Window::new(format!("{name} ({peer})"))
        .id(id)
        .open(&mut open)
        .default_pos([40.0 + offset, 40.0 + offset])
        .default_size([420.0, 440.0])
        .min_size([300.0, 260.0])
        .resizable(true)
        .collapsible(true)
        .show(ctx, |ui| {
            // Header: status and actions
            ui.horizontal(|ui| {
                widgets::status_icon(ui, status, 16.0);
                let label = match &contact {
                    Some(c) if !c.authorized => "Awaiting authorization".to_string(),
                    Some(_) => status.label().to_string(),
                    None => "Not in your list".to_string(),
                };
                ui.label(RichText::new(label).color(widgets::status_color(status)).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Info").on_hover_text("User details").clicked() {
                        actions.push(Action::UserInfo);
                    }
                    if ui
                        .small_button("Send file")
                        .on_hover_text("Send a file (or drop it on this window)")
                        .clicked()
                    {
                        w.show_file_box = !w.show_file_box;
                    }
                    if contact.is_some() {
                        if ui.small_button("Remove").on_hover_text("Remove from contact list").clicked() {
                            actions.push(Action::RemoveContact);
                        }
                    } else if ui.small_button("Add").on_hover_text("Add to contact list").clicked() {
                        actions.push(Action::AddContact);
                    }
                });
            });
            if let Some(away) = contact.as_ref().and_then(|c| c.away_message.clone()) {
                ui.label(RichText::new(format!("“{away}”")).italics().color(widgets::AUTOREPLY));
            }
            if w.show_file_box {
                ui.horizontal(|ui| {
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut w.file_path)
                            .hint_text("/path/to/file")
                            .desired_width(ui.available_width() - 60.0),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if (ui.button("Send").clicked() || enter) && !w.file_path.trim().is_empty() {
                        let p = expand_home(w.file_path.trim());
                        actions.push(Action::SendFile(p));
                        w.file_path.clear();
                        w.show_file_box = false;
                    }
                });
            }
            ui.separator();

            // Message log
            let input_height = 86.0;
            let log_height = (ui.available_height() - input_height).max(80.0);
            egui::Frame::new()
                .fill(Color32::WHITE)
                .stroke(egui::Stroke::new(1.0, Color32::from_rgb(190, 200, 215)))
                .corner_radius(3.0)
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt(("log", peer))
                        .max_height(log_height)
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            if has_more && ui.small_button("Load older messages").clicked() {
                                actions.push(Action::LoadOlder);
                            }
                            if lines.is_empty() {
                                ui.label(RichText::new("No messages yet.").color(widgets::SYSTEM));
                            }
                            for line in &lines {
                                render_line(ui, line, &name, &my_nick);
                            }
                        });
                });

            // Typing indicator (always reserve the row to avoid jumping)
            let typing_text = if typing {
                format!("{name} is typing…")
            } else {
                String::new()
            };
            ui.label(RichText::new(typing_text).italics().small().color(widgets::SYSTEM));

            // Input
            let input_id = egui::Id::unique(("chat_input", peer));
            let focused = ui.memory(|m| m.has_focus(input_id));
            // `consume_key` ignores an extra Shift, so check it explicitly:
            // Shift+Enter must stay a newline inside the text box.
            let enter = focused
                && !ui.input(|i| i.modifiers.shift)
                && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            ui.horizontal(|ui| {
                let r = ui.add(
                    egui::TextEdit::multiline(&mut w.input)
                        .id(input_id)
                        .desired_rows(2)
                        .hint_text("Type a message (Enter sends, Shift+Enter: new line)")
                        .desired_width(ui.available_width() - 64.0),
                );
                if w.focus_input {
                    r.request_focus();
                    w.focus_input = false;
                }
                if r.changed() {
                    actions.push(Action::TypingChanged(!w.input.trim().is_empty()));
                }
                let send = ui.add_sized([56.0, 40.0], egui::Button::new(RichText::new("Send").strong()));
                if (send.clicked() || enter) && !w.input.trim().is_empty() {
                    actions.push(Action::Send(std::mem::take(&mut w.input)));
                    r.request_focus();
                }
            });

            if hovering_files {
                let rect = ui.max_rect();
                ui.painter().rect_filled(rect, 4.0, Color32::from_rgba_unmultiplied(40, 90, 160, 60));
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Drop to send file",
                    egui::FontId::proportional(18.0),
                    widgets::ACCENT,
                );
            }
        });

    let mut rect = None;
    let mut visible = false;
    if let Some(r) = &resp {
        rect = Some(r.response.rect);
        visible = r.inner.is_some();
    }
    if !open {
        actions.push(Action::Closed);
    }
    w.open = open;
    if open && visible {
        app.model.mark_read(peer);
    }
    (actions, rect)
}

fn render_line(ui: &mut egui::Ui, line: &icq_client::model::ChatLine, peer_name: &str, my_nick: &str) {
    let time = format_time(line.timestamp);
    match line.kind {
        LineKind::System => {
            ui.label(
                RichText::new(format!("[{time}] {}", line.text))
                    .italics()
                    .small()
                    .color(widgets::SYSTEM),
            );
        }
        LineKind::AutoReply => {
            ui.label(
                RichText::new(format!("[{time}] Auto-reply from {peer_name}: {}", line.text))
                    .italics()
                    .color(widgets::AUTOREPLY),
            );
        }
        LineKind::Incoming | LineKind::Outgoing | LineKind::Pending => {
            let (who, color) = if line.kind == LineKind::Incoming {
                (peer_name, widgets::INCOMING)
            } else {
                (my_nick, widgets::OUTGOING)
            };
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label(RichText::new(who).strong().color(color));
                ui.label(RichText::new(format!("({time})")).small().color(widgets::SYSTEM));
                if line.offline {
                    ui.label(RichText::new("(offline)").small().color(widgets::AUTOREPLY));
                }
                if line.queued {
                    ui.label(
                        RichText::new("(queued — will be delivered when online)")
                            .small()
                            .color(widgets::AUTOREPLY),
                    );
                }
                if line.kind == LineKind::Pending {
                    ui.label(RichText::new("sending…").small().italics().color(widgets::SYSTEM));
                }
            });
            let text_color = if line.kind == LineKind::Pending {
                Color32::from_rgb(120, 120, 120)
            } else {
                Color32::from_rgb(20, 20, 25)
            };
            ui.add(egui::Label::new(RichText::new(&line.text).color(text_color)).wrap());
            ui.add_space(3.0);
        }
    }
}

fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(p)
}
