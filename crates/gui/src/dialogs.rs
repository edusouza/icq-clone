//! Secondary windows: search, transfers, file offers, authorization requests,
//! profile editor/viewer and the away-message dialog.

use std::path::Path;

use eframe::egui::{self, Color32, RichText};
use icq_client::model::{format_size, TransferState};
use icq_client::protocol::{ClientMsg, Gender, ProfileUpdate, SearchQuery, Status, Uin};
use icq_client::Command;

use crate::app::App;
use crate::widgets;

#[derive(Default)]
pub struct SearchState {
    pub text: String,
    pub online_only: bool,
    pub request_message: String,
}

pub struct AwayDialog {
    pub status: Status,
    pub text: String,
}

pub struct ProfileEditor {
    pub profile: ProfileUpdate,
    pub age_text: String,
    pub old_password: String,
    pub new_password: String,
    pub confirm_password: String,
    pub password_error: Option<String>,
    pub open: bool,
}

impl ProfileEditor {
    pub fn new(profile: ProfileUpdate) -> ProfileEditor {
        ProfileEditor {
            age_text: profile.age.map(|a| a.to_string()).unwrap_or_default(),
            profile,
            old_password: String::new(),
            new_password: String::new(),
            confirm_password: String::new(),
            password_error: None,
            open: true,
        }
    }
}

pub fn show_all(app: &mut App, ctx: &egui::Context) {
    search_window(app, ctx);
    transfers_window(app, ctx);
    file_offers(app, ctx);
    auth_window(app, ctx);
    profile_editor(app, ctx);
    profile_viewers(app, ctx);
    away_dialog(app, ctx);
}

fn search_window(app: &mut App, ctx: &egui::Context) {
    if !app.show_search {
        return;
    }
    let mut open = true;
    let mut actions: Vec<ClientMsg> = Vec::new();
    let mut open_chat = None;
    let mut info = None;
    egui::Window::new("Find / Add users")
        .open(&mut open)
        .default_size([560.0, 380.0])
        .default_pos([120.0, 80.0])
        .show(ctx, |ui| {
            let s = &mut app.search;
            ui.horizontal(|ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut s.text)
                        .hint_text("UIN, nickname, name or e-mail")
                        .desired_width(260.0),
                );
                ui.checkbox(&mut s.online_only, "Online only");
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("Search").clicked() || enter {
                    let text = s.text.trim();
                    let query = match text.parse::<Uin>() {
                        Ok(uin) => SearchQuery {
                            uin: Some(uin),
                            text: None,
                            online_only: s.online_only,
                        },
                        Err(_) => SearchQuery {
                            uin: None,
                            text: (!text.is_empty()).then(|| text.to_string()),
                            online_only: s.online_only,
                        },
                    };
                    actions.push(ClientMsg::Search { query });
                }
            });
            ui.horizontal(|ui| {
                ui.label("Authorization request message:");
                ui.add(
                    egui::TextEdit::singleline(&mut s.request_message)
                        .hint_text("Please add me to your list")
                        .desired_width(240.0),
                );
            });
            ui.separator();
            let my_uin = app.model.my_uin();
            match &app.model.search_results {
                None => {
                    ui.label(RichText::new("Search for people by UIN, nickname, name or e-mail.").color(widgets::SYSTEM));
                }
                Some(results) if results.is_empty() => {
                    ui.label(RichText::new("Nobody found.").color(widgets::SYSTEM));
                }
                Some(results) => {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        egui::Grid::new("search_results")
                            .striped(true)
                            .num_columns(6)
                            .spacing([10.0, 6.0])
                            .show(ui, |ui| {
                                for h in ["", "UIN", "Nickname", "Name", "E-mail", ""] {
                                    ui.label(RichText::new(h).strong());
                                }
                                ui.end_row();
                                for r in results {
                                    let st = if r.online { Status::Online } else { Status::Offline };
                                    widgets::status_icon(ui, st, 14.0);
                                    ui.label(r.uin.to_string());
                                    ui.label(&r.nickname);
                                    ui.label(format!("{} {}", r.first_name, r.last_name).trim().to_string());
                                    ui.label(&r.email);
                                    ui.horizontal(|ui| {
                                        let is_me = Some(r.uin) == my_uin;
                                        let in_list = app.model.contacts.contains_key(&r.uin);
                                        let add_label = if r.require_auth { "Add (auth)" } else { "Add" };
                                        if ui
                                            .add_enabled(!is_me && !in_list, egui::Button::new(add_label).small())
                                            .on_hover_text(if r.require_auth {
                                                "This user requires authorization"
                                            } else {
                                                "Add to your contact list"
                                            })
                                            .clicked()
                                        {
                                            actions.push(ClientMsg::AddContact {
                                                uin: r.uin,
                                                request_message: s.request_message.clone(),
                                            });
                                        }
                                        if ui.add_enabled(!is_me, egui::Button::new("Message").small()).clicked() {
                                            app.model.names.entry(r.uin).or_insert_with(|| r.nickname.clone());
                                            open_chat = Some(r.uin);
                                        }
                                        if ui.small_button("Info").clicked() {
                                            info = Some(r.uin);
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                    });
                }
            }
        });
    app.show_search = open;
    for a in actions {
        app.send(a);
    }
    if let Some(uin) = open_chat {
        app.open_chat(uin);
    }
    if let Some(uin) = info {
        app.request_profile(uin);
    }
}

fn open_folder(path: &Path) {
    let dir = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent().map(Path::to_path_buf).unwrap_or_default()
    };
    let cmd = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(cmd).arg(dir).spawn();
}

fn transfers_window(app: &mut App, ctx: &egui::Context) {
    if !app.show_transfers {
        return;
    }
    let mut open = true;
    let mut commands = Vec::new();
    let mut clear = false;
    let download_dir = app.download_dir();
    egui::Window::new("File transfers")
        .open(&mut open)
        .default_size([460.0, 300.0])
        .default_pos([160.0, 120.0])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Downloads: {}", download_dir.display())).small());
                if ui.small_button("Open").clicked() {
                    let _ = std::fs::create_dir_all(&download_dir);
                    open_folder(&download_dir);
                }
                if ui.small_button("Clear finished").clicked() {
                    clear = true;
                }
            });
            ui.separator();
            if app.model.transfers.is_empty() {
                ui.label(RichText::new("No transfers yet. Use \"Send file\" in a chat window or drop a file on it.").color(widgets::SYSTEM));
            }
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for t in app.model.transfers.values().rev() {
                    let peer = app.model.display_name(t.peer);
                    let dir = if t.incoming { format!("from {peer}") } else { format!("to {peer}") };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&t.file_name).strong());
                        ui.label(RichText::new(dir).small().color(widgets::SYSTEM));
                    });
                    let state = match &t.state {
                        TransferState::Offered if t.incoming => "Waiting for your answer".to_string(),
                        TransferState::Offered => "Waiting for the other side to accept".to_string(),
                        TransferState::Active => {
                            let secs = t.started.elapsed().as_secs_f64().max(0.1);
                            format!("{}/s", format_size((t.bytes as f64 / secs) as u64))
                        }
                        TransferState::Completed => "Completed".to_string(),
                        TransferState::Rejected => "Declined".to_string(),
                        TransferState::Failed(r) => format!("Failed: {r}"),
                    };
                    let bar = egui::ProgressBar::new(t.fraction()).text(format!(
                        "{} / {}  —  {state}",
                        format_size(t.bytes),
                        format_size(t.size)
                    ));
                    let bar = match t.state {
                        TransferState::Failed(_) | TransferState::Rejected => bar.fill(Color32::from_rgb(200, 120, 120)),
                        TransferState::Completed => bar.fill(Color32::from_rgb(90, 170, 90)),
                        _ => bar,
                    };
                    ui.add(bar);
                    ui.horizontal(|ui| {
                        if !t.state.is_finished() && ui.small_button("Cancel").clicked() {
                            commands.push(Command::CancelFile { transfer_id: t.id });
                        }
                        if t.state == TransferState::Completed {
                            if let Some(p) = &t.path {
                                if ui.small_button("Open folder").clicked() {
                                    open_folder(p);
                                }
                            }
                        }
                    });
                    ui.separator();
                }
            });
        });
    app.show_transfers = open;
    for c in commands {
        app.command(c);
    }
    if clear {
        app.model.transfers.retain(|_, t| !t.state.is_finished());
    }
}

fn file_offers(app: &mut App, ctx: &egui::Context) {
    let offers: Vec<_> = app
        .model
        .transfers
        .values()
        .filter(|t| t.incoming && t.state == TransferState::Offered && !app.answered_offers.contains(&t.id))
        .cloned()
        .collect();
    for (i, t) in offers.into_iter().enumerate() {
        let name = app.model.display_name(t.peer);
        let mut answer = None;
        egui::Window::new("Incoming file")
            .id(egui::Id::unique(("offer", t.id)))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::RIGHT_BOTTOM, [-270.0, -20.0 - 120.0 * i as f32])
            .show(ctx, |ui| {
                ui.label(format!("{name} ({}) wants to send you:", t.peer));
                ui.label(RichText::new(&t.file_name).strong());
                ui.label(RichText::new(format_size(t.size)).color(widgets::SYSTEM));
                ui.horizontal(|ui| {
                    if ui.button("Accept").clicked() {
                        answer = Some(true);
                    }
                    if ui.button("Decline").clicked() {
                        answer = Some(false);
                    }
                });
            });
        if let Some(accept) = answer {
            app.answered_offers.insert(t.id);
            app.command(if accept {
                Command::AcceptFile { transfer_id: t.id }
            } else {
                Command::RejectFile { transfer_id: t.id }
            });
            if accept {
                app.show_transfers = true;
            }
        }
    }
}

fn auth_window(app: &mut App, ctx: &egui::Context) {
    if !app.show_auth {
        return;
    }
    let mut open = true;
    let mut answers = Vec::new();
    let mut info = None;
    egui::Window::new("Authorization requests")
        .open(&mut open)
        .default_size([380.0, 220.0])
        .default_pos([200.0, 160.0])
        .show(ctx, |ui| {
            if app.model.auth_requests.is_empty() {
                ui.label(RichText::new("No pending requests.").color(widgets::SYSTEM));
            }
            for r in &app.model.auth_requests {
                let uin = r.from.uin;
                ui.label(
                    RichText::new(format!("{} ({uin}) wants to add you to their contact list", r.from.nickname))
                        .strong(),
                );
                if !r.message.trim().is_empty() {
                    ui.label(RichText::new(format!("“{}”", r.message.trim())).italics());
                }
                let reply = app.auth_replies.entry(uin).or_default();
                ui.add(egui::TextEdit::singleline(reply).hint_text("Optional reply").desired_width(300.0));
                ui.horizontal(|ui| {
                    if ui.button("Authorize").clicked() {
                        answers.push((uin, true, reply.clone()));
                    }
                    if ui.button("Deny").clicked() {
                        answers.push((uin, false, reply.clone()));
                    }
                    if ui.small_button("Info").clicked() {
                        info = Some(uin);
                    }
                });
                ui.separator();
            }
        });
    app.show_auth = open;
    let had_answers = !answers.is_empty();
    for (uin, grant, text) in answers {
        let msg = app.model.answer_auth(uin, grant, &text);
        app.auth_replies.remove(&uin);
        app.send(msg);
    }
    if had_answers && app.model.auth_requests.is_empty() {
        app.show_auth = false;
    }
    if let Some(uin) = info {
        app.request_profile(uin);
    }
}

fn gender_label(g: Option<Gender>) -> &'static str {
    g.map_or("Not specified", Gender::label)
}

fn profile_editor(app: &mut App, ctx: &egui::Context) {
    let Some(ed) = app.profile_editor.as_mut() else {
        return;
    };
    let mut open = ed.open;
    let mut out: Vec<ClientMsg> = Vec::new();
    let uin = app.model.my_uin().unwrap_or(0);
    egui::Window::new(format!("My profile ({uin})"))
        .open(&mut open)
        .default_pos([220.0, 60.0])
        .resizable(false)
        .show(ctx, |ui| {
            let p = &mut ed.profile;
            egui::Grid::new("profile_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                for (label, field) in [
                    ("Nickname", &mut p.nickname),
                    ("First name", &mut p.first_name),
                    ("Last name", &mut p.last_name),
                    ("E-mail", &mut p.email),
                    ("City", &mut p.city),
                    ("Country", &mut p.country),
                ] {
                    ui.label(label);
                    ui.add(egui::TextEdit::singleline(field).desired_width(220.0));
                    ui.end_row();
                }
                ui.label("Age");
                ui.add(egui::TextEdit::singleline(&mut ed.age_text).desired_width(60.0));
                ui.end_row();
                ui.label("Gender");
                egui::ComboBox::from_id_salt("gender")
                    .selected_text(gender_label(p.gender))
                    .show_ui(ui, |ui| {
                        for g in [None, Some(Gender::Female), Some(Gender::Male), Some(Gender::Other)] {
                            ui.selectable_value(&mut p.gender, g, gender_label(g));
                        }
                    });
                ui.end_row();
                ui.label("About me");
                ui.add(egui::TextEdit::multiline(&mut p.about).desired_rows(3).desired_width(220.0));
                ui.end_row();
                ui.label("Privacy");
                ui.checkbox(&mut p.require_auth, "Others need my authorization to add me");
                ui.end_row();
            });
            if ui.button("Save profile").clicked() {
                let mut profile = p.clone();
                profile.age = ed.age_text.trim().parse().ok();
                out.push(ClientMsg::UpdateProfile { profile });
            }
            ui.separator();
            ui.label(RichText::new("Change password").strong());
            egui::Grid::new("pw_grid").num_columns(2).show(ui, |ui| {
                for (label, field) in [
                    ("Current", &mut ed.old_password),
                    ("New", &mut ed.new_password),
                    ("Confirm", &mut ed.confirm_password),
                ] {
                    ui.label(label);
                    ui.add(egui::TextEdit::singleline(field).password(true).desired_width(180.0));
                    ui.end_row();
                }
            });
            if let Some(e) = &ed.password_error {
                ui.label(RichText::new(e).color(widgets::ERROR));
            }
            if ui.button("Change password").clicked() {
                if ed.new_password != ed.confirm_password {
                    ed.password_error = Some("The new passwords do not match".into());
                } else if ed.new_password.chars().count() < 4 {
                    ed.password_error = Some("The password needs at least 4 characters".into());
                } else {
                    ed.password_error = None;
                    out.push(ClientMsg::ChangePassword {
                        old_password: std::mem::take(&mut ed.old_password),
                        new_password: std::mem::take(&mut ed.new_password),
                    });
                    ed.confirm_password.clear();
                }
            }
        });
    ed.open = open;
    if !open {
        app.profile_editor = None;
    }
    for m in out {
        app.send(m);
    }
}

fn profile_viewers(app: &mut App, ctx: &egui::Context) {
    let uins: Vec<Uin> = app.profile_windows.iter().copied().collect();
    for uin in uins {
        let Some(info) = app.model.user_info.get(&uin).cloned() else {
            continue;
        };
        let mut open = true;
        let mut chat = false;
        let mut add = false;
        let in_list = app.model.contacts.contains_key(&uin);
        let is_me = app.model.my_uin() == Some(uin);
        egui::Window::new(format!("User info: {} ({uin})", info.nickname))
            .id(egui::Id::unique(("profile", uin)))
            .open(&mut open)
            .resizable(false)
            .default_pos([260.0, 100.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    widgets::status_icon(ui, app.model.contact_status(uin), 18.0);
                    ui.label(RichText::new(&info.nickname).size(18.0).strong());
                });
                egui::Grid::new(("info_grid", uin)).num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                    let rows = [
                        ("UIN", uin.to_string()),
                        ("Name", info.full_name()),
                        ("E-mail", info.email.clone()),
                        ("Age", info.age.map(|a| a.to_string()).unwrap_or_default()),
                        ("Gender", info.gender.map(|g| g.label().to_string()).unwrap_or_default()),
                        ("City", info.city.clone()),
                        ("Country", info.country.clone()),
                        (
                            "Authorization",
                            if info.require_auth { "Required" } else { "Not required" }.to_string(),
                        ),
                    ];
                    for (k, v) in rows {
                        ui.label(RichText::new(k).color(widgets::SYSTEM));
                        ui.label(if v.is_empty() { "—".to_string() } else { v });
                        ui.end_row();
                    }
                });
                if !info.about.trim().is_empty() {
                    ui.separator();
                    ui.label(RichText::new("About").color(widgets::SYSTEM));
                    ui.add(egui::Label::new(&info.about).wrap());
                }
                if !is_me {
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Send message").clicked() {
                            chat = true;
                        }
                        if !in_list && ui.button("Add to list").clicked() {
                            add = true;
                        }
                    });
                }
            });
        if !open {
            app.profile_windows.remove(&uin);
        }
        if chat {
            app.open_chat(uin);
        }
        if add {
            app.send(ClientMsg::AddContact {
                uin,
                request_message: String::new(),
            });
        }
    }
}

fn away_dialog(app: &mut App, ctx: &egui::Context) {
    let Some(d) = app.away_dialog.as_mut() else {
        return;
    };
    let mut result = None;
    egui::Window::new(format!("{} message", d.status.label()))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                widgets::status_icon(ui, d.status, 18.0);
                ui.label("People who write to you will see this message:");
            });
            ui.add(egui::TextEdit::multiline(&mut d.text).desired_rows(3).desired_width(320.0));
            ui.horizontal(|ui| {
                if ui.button("OK").clicked() {
                    result = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    result = Some(false);
                }
            });
        });
    match result {
        Some(true) => {
            let d = app.away_dialog.take().expect("dialog open");
            let text = d.text.trim().to_string();
            if !text.is_empty() {
                app.profile.config.away_message = text.clone();
                app.save_config();
            }
            let msg = app
                .model
                .set_status(d.status, (!text.is_empty()).then_some(text));
            app.send(msg);
        }
        Some(false) => app.away_dialog = None,
        None => {}
    }
}
