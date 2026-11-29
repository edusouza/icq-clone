//! Desktop GUI client for the ICQ clone (egui/eframe).

mod app;
mod chat;
mod dialogs;
mod login;
mod widgets;

use std::path::PathBuf;

use clap::Parser;
use eframe::egui;
use icq_client::config::Profile;

/// ICQ clone desktop client.
#[derive(Parser, Debug)]
#[command(version, about)]
pub struct Args {
    /// Directory with this profile's settings (default: user config dir).
    #[arg(long)]
    config_dir: Option<PathBuf>,
    /// Server address (host or host:port); overrides the saved one.
    #[arg(long)]
    server: Option<String>,
    /// Connect without TLS.
    #[arg(long)]
    no_tls: bool,
    /// Log in on startup with the saved UIN and password.
    #[arg(long)]
    auto_login: bool,
    /// Open a conversation with this UIN after logging in.
    #[arg(long, value_name = "UIN")]
    open_chat: Option<u32>,
}

fn main() -> eframe::Result {
    let args = Args::parse();
    let mut profile = Profile::load(args.config_dir.clone());
    if let Some(server) = &args.server {
        profile.config.server = server.clone();
    }
    if args.no_tls {
        profile.config.tls = false;
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ICQ Clone")
            .with_inner_size([1000.0, 700.0])
            .with_min_inner_size([520.0, 420.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "ICQ Clone",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, profile, args)))),
    )
}
