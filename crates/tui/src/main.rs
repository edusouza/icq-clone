//! Terminal client for the ICQ clone.

mod app;
mod form;
mod ui;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use clap::Parser;
use icq_client::config::Profile;
use ratatui::crossterm::event::{self, Event, KeyEventKind};

/// ICQ clone — terminal client.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Args {
    /// Profile directory (settings, pinned certificates). Use different
    /// directories to run several accounts on one machine.
    #[arg(long)]
    config_dir: Option<PathBuf>,
    /// Server address (host or host:port), overrides the saved one.
    #[arg(long)]
    server: Option<String>,
    /// Connect without TLS.
    #[arg(long)]
    no_tls: bool,
    /// UIN to pre-fill on the login screen.
    #[arg(long)]
    uin: Option<u32>,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let mut profile = Profile::load(args.config_dir);
    if let Some(s) = args.server {
        profile.config.server = s;
    }
    if args.no_tls {
        profile.config.tls = false;
    }
    if let Some(uin) = args.uin {
        profile.config.uin = Some(uin);
    }

    let mut app = app::App::new(profile);
    let mut terminal = ratatui::init();
    let result = (|| -> Result<()> {
        while !app.quit {
            app.tick();
            terminal.draw(|f| ui::draw(f, &app))?;
            if event::poll(Duration::from_millis(100))? {
                match event::read()? {
                    Event::Key(k) if k.kind != KeyEventKind::Release => app.on_key(k),
                    Event::Paste(text) => {
                        for c in text.chars().filter(|c| !c.is_control()) {
                            app.on_key(event::KeyEvent::from(event::KeyCode::Char(c)));
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    })();
    ratatui::restore();
    result
}
