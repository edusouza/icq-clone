//! Login and registration screens.

use eframe::egui::{self, Color32, RichText};
use icq_client::config::ClientConfig;
use icq_client::protocol::{ClientMsg, Status, Uin};

use crate::app::App;
use crate::widgets;

pub struct LoginForm {
    pub server: String,
    pub tls: bool,
    pub trust_new_cert: bool,
    /// Shown after a certificate mismatch.
    pub show_trust: bool,
    pub uin_text: String,
    pub password: String,
    pub save_password: bool,
    pub status: Status,
}

impl LoginForm {
    pub fn from_config(c: &ClientConfig) -> LoginForm {
        LoginForm {
            server: c.server.clone(),
            tls: c.tls,
            trust_new_cert: false,
            show_trust: false,
            uin_text: c.uin.map(|u| u.to_string()).unwrap_or_default(),
            password: if c.save_password {
                c.password.clone().unwrap_or_default()
            } else {
                String::new()
            },
            save_password: c.save_password,
            status: if c.initial_status == Status::Offline {
                Status::Online
            } else {
                c.initial_status
            },
        }
    }

    pub fn uin(&self) -> Option<Uin> {
        self.uin_text.trim().parse().ok()
    }

    pub fn uin_valid(&self) -> bool {
        self.uin().is_some()
    }

    pub fn apply_to(&self, c: &mut ClientConfig) {
        c.server = self.server.trim().to_string();
        c.tls = self.tls;
        if let Some(uin) = self.uin() {
            c.uin = Some(uin);
        }
        c.save_password = self.save_password;
        c.password = self.save_password.then(|| self.password.clone());
        c.initial_status = self.status;
    }
}

#[derive(Default)]
pub struct RegisterForm {
    pub nickname: String,
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub password: String,
    pub confirm: String,
    pub error: Option<String>,
    pub registered: Option<Uin>,
}

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.08).min(60.0));
        egui::Frame::new()
            .fill(Color32::from_rgb(250, 251, 253))
            .stroke(egui::Stroke::new(1.0, Color32::from_rgb(170, 185, 205)))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::same(20))
            .shadow(egui::epaint::Shadow {
                offset: [2, 4],
                blur: 12,
                spread: 0,
                color: Color32::from_black_alpha(40),
            })
            .show(ui, |ui| {
                ui.set_width(340.0);
                ui.horizontal(|ui| {
                    widgets::logo(ui, 44.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("ICQ Clone").size(24.0).strong().color(widgets::ACCENT));
                        ui.label(RichText::new("Classic instant messaging").italics().color(widgets::SYSTEM));
                    });
                });
                ui.add_space(8.0);
                add(ui)
            })
            .inner
    })
    .inner
}

fn server_fields(app: &mut App, ui: &mut egui::Ui) {
    egui::CollapsingHeader::new("Connection settings")
        .default_open(false)
        .show(ui, |ui| {
            egui::Grid::new("server_grid").num_columns(2).show(ui, |ui| {
                ui.label("Server:");
                ui.add(egui::TextEdit::singleline(&mut app.login.server).hint_text("host:5190"));
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut app.login.tls, "Encrypted connection (TLS)");
                ui.end_row();
            });
            if !app.login.tls {
                ui.label(
                    RichText::new("Without TLS your password and messages travel in clear text.")
                        .small()
                        .color(widgets::ERROR),
                );
            }
        });
    if app.login.show_trust {
        ui.add_space(4.0);
        egui::Frame::new()
            .fill(Color32::from_rgb(255, 235, 235))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(
                        "The server presented a different certificate than the one \
                         remembered for it. Only continue if the server operator told \
                         you the certificate was replaced.",
                    )
                    .color(widgets::ERROR),
                );
                ui.checkbox(&mut app.login.trust_new_cert, "Trust the new certificate");
            });
    }
}

fn busy(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spinner();
        let text = match app.model.phase {
            icq_client::model::Phase::Connected => "Connected, logging in…",
            _ => "Connecting…",
        };
        ui.label(text);
        if ui.button("Cancel").clicked() {
            app.cancel_connecting();
        }
    });
}

fn error_box(ui: &mut egui::Ui, err: &str) {
    egui::Frame::new()
        .fill(Color32::from_rgb(255, 235, 235))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(err).color(widgets::ERROR));
        });
}

pub fn login_ui(app: &mut App, ui: &mut egui::Ui) {
    card(ui, |ui| {
        let connecting = app.is_connecting();
        let mut submit = false;
        ui.add_enabled_ui(!connecting, |ui| {
            egui::Grid::new("login_grid")
                .num_columns(2)
                .spacing([8.0, 8.0])
                .show(ui, |ui| {
                    ui.label("UIN:");
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut app.login.uin_text)
                            .hint_text("your number")
                            .desired_width(200.0),
                    );
                    submit |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.end_row();
                    ui.label("Password:");
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut app.login.password)
                            .password(true)
                            .desired_width(200.0),
                    );
                    submit |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.end_row();
                    ui.label("Status:");
                    ui.horizontal(|ui| {
                        widgets::status_icon(ui, app.login.status, 16.0);
                        egui::ComboBox::from_id_salt("login_status")
                            .selected_text(app.login.status.label())
                            .show_ui(ui, |ui| {
                                for s in Status::SELECTABLE {
                                    ui.selectable_value(&mut app.login.status, s, s.label());
                                }
                            });
                    });
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut app.login.save_password, "Save password");
                    ui.end_row();
                });
            server_fields(app, ui);
        });
        ui.add_space(8.0);
        if let Some(err) = app.login_error.clone() {
            error_box(ui, &err);
            ui.add_space(4.0);
        }
        if connecting {
            busy(app, ui);
        } else {
            ui.horizontal(|ui| {
                let login = ui.add_sized(
                    [120.0, 28.0],
                    egui::Button::new(RichText::new("Connect").strong()),
                );
                if login.clicked() || submit {
                    app.start_login();
                }
                if ui.button("Register new UIN…").clicked() {
                    app.show_register = true;
                    app.register.error = None;
                    app.register.registered = None;
                }
            });
        }
    });
}

pub fn register_ui(app: &mut App, ui: &mut egui::Ui) {
    card(ui, |ui| {
        if let Some(uin) = app.register.registered {
            ui.vertical_centered(|ui| {
                ui.label("Registration complete! Your new UIN is");
                ui.label(
                    RichText::new(uin.to_string())
                        .size(36.0)
                        .strong()
                        .color(widgets::ACCENT),
                );
                ui.label(
                    RichText::new("Write it down: you will log in with this number.")
                        .color(widgets::SYSTEM),
                );
                ui.add_space(8.0);
                if ui.button("Go to login").clicked() {
                    app.show_register = false;
                }
            });
            return;
        }

        ui.label(RichText::new("Register a new UIN").strong().size(16.0));
        ui.add_space(4.0);
        let connecting = app.is_connecting();
        let f = &mut app.register;
        ui.add_enabled_ui(!connecting, |ui| {
            egui::Grid::new("register_grid")
                .num_columns(2)
                .spacing([8.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Nickname *");
                    ui.add(egui::TextEdit::singleline(&mut f.nickname).desired_width(200.0));
                    ui.end_row();
                    ui.label("First name");
                    ui.add(egui::TextEdit::singleline(&mut f.first_name).desired_width(200.0));
                    ui.end_row();
                    ui.label("Last name");
                    ui.add(egui::TextEdit::singleline(&mut f.last_name).desired_width(200.0));
                    ui.end_row();
                    ui.label("E-mail");
                    ui.add(egui::TextEdit::singleline(&mut f.email).desired_width(200.0));
                    ui.end_row();
                    ui.label("Password *");
                    ui.add(
                        egui::TextEdit::singleline(&mut f.password)
                            .password(true)
                            .desired_width(200.0),
                    );
                    ui.end_row();
                    ui.label("Confirm *");
                    ui.add(
                        egui::TextEdit::singleline(&mut f.confirm)
                            .password(true)
                            .desired_width(200.0),
                    );
                    ui.end_row();
                });
        });
        ui.add_enabled_ui(!connecting, |ui| server_fields(app, ui));
        ui.add_space(6.0);
        if let Some(err) = app.register.error.clone() {
            error_box(ui, &err);
        }
        if connecting {
            busy(app, ui);
            return;
        }
        ui.horizontal(|ui| {
            if ui
                .add_sized([120.0, 28.0], egui::Button::new(RichText::new("Register").strong()))
                .clicked()
            {
                let f = &app.register;
                let err = if f.nickname.trim().is_empty() {
                    Some("Choose a nickname")
                } else if f.password.chars().count() < 4 {
                    Some("The password needs at least 4 characters")
                } else if f.password != f.confirm {
                    Some("The passwords do not match")
                } else {
                    None
                };
                match err {
                    Some(e) => app.register.error = Some(e.into()),
                    None => {
                        let msg = ClientMsg::Register {
                            password: f.password.clone(),
                            nickname: f.nickname.trim().to_string(),
                            first_name: f.first_name.trim().to_string(),
                            last_name: f.last_name.trim().to_string(),
                            email: f.email.trim().to_string(),
                        };
                        app.start_register(msg);
                    }
                }
            }
            if ui.button("Back").clicked() {
                app.show_register = false;
            }
        });
    });
}
