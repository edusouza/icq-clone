//! Rendering.

use icq_client::model::{format_time, LineKind, Notice, Phase};
use icq_client::protocol::Status;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, Focus, Screen};
use crate::form::Form;

const ACCENT: Color = Color::Rgb(90, 190, 90);

pub fn status_color(s: Status) -> Color {
    match s {
        Status::Online => Color::Green,
        Status::FreeForChat => Color::LightGreen,
        Status::Away => Color::Yellow,
        Status::NotAvailable => Color::Rgb(255, 150, 0),
        Status::Occupied | Status::DoNotDisturb => Color::LightRed,
        Status::Invisible => Color::Gray,
        Status::Offline => Color::Red,
    }
}

pub fn status_symbol(s: Status) -> &'static str {
    match s {
        Status::Online => "●",
        Status::FreeForChat => "✿",
        Status::Away => "◐",
        Status::NotAvailable => "◑",
        Status::Occupied => "◉",
        Status::DoNotDisturb => "⊘",
        Status::Invisible => "◌",
        Status::Offline => "○",
    }
}

pub fn draw(f: &mut Frame, app: &App) {
    match app.screen {
        Screen::Login | Screen::Register => draw_form_screen(f, app),
        Screen::Main => draw_main(f, app),
    }
}

fn title_block(title: &str) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(ACCENT))
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ))
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

fn draw_form_screen(f: &mut Frame, app: &App) {
    let register = app.screen == Screen::Register;
    let form: &Form = if register { &app.register } else { &app.login };
    let msg_lines = app
        .form_message
        .as_ref()
        .map_or(0, |(m, _)| m.lines().map(|l| l.len() as u16 / 66 + 1).sum::<u16>() + 1);
    let height = form.fields.len() as u16 + 9 + msg_lines;
    let area = centered(f.area(), 74, height);
    f.render_widget(Clear, area);
    let title = if register {
        "ICQ Clone · Register a new UIN"
    } else {
        "ICQ Clone · Login"
    };
    let block = title_block(title);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let mut lines = vec![
        Line::from(vec![
            Span::styled("  ✿ ", Style::default().fg(ACCENT).bold()),
            Span::styled(
                if register {
                    "Pick a nickname and password; the server assigns your UIN."
                } else {
                    "Log in with your UIN. No account yet? Press F2 to register."
                },
                Style::default().fg(Color::Gray),
            ),
        ]),
        Line::from(""),
    ];
    for (i, field) in form.fields.iter().enumerate() {
        let focused = i == form.focus;
        let label = Span::styled(
            format!("{:>14}  ", field.label),
            if focused {
                Style::default().fg(ACCENT).bold()
            } else {
                Style::default().fg(Color::Gray)
            },
        );
        let mut value = field.display();
        if focused && field.is_editable_text() {
            value.push('▏');
        }
        let value_style = if focused {
            Style::default().bg(Color::Rgb(40, 60, 40)).fg(Color::White)
        } else {
            Style::default().fg(Color::White)
        };
        lines.push(Line::from(vec![
            label,
            Span::styled(format!("{value:<40}"), value_style),
        ]));
    }
    lines.push(Line::from(""));
    if let Some((m, is_err)) = &app.form_message {
        let style = if *is_err {
            Style::default().fg(Color::LightRed)
        } else {
            Style::default().fg(Color::LightGreen)
        };
        for l in m.lines() {
            lines.extend(wrap_line(vec![Span::raw("  ")], l, style, inner.width as usize));
        }
        lines.push(Line::from(""));
    }
    let keys = if register {
        "Enter register · Tab/↑↓ move · F2/Esc back to login · Ctrl+C quit"
    } else {
        "Enter log in · Tab/↑↓ move · ←→/Space toggle · F2 register · Esc quit"
    };
    lines.push(Line::from(Span::styled(
        format!("  {keys}"),
        Style::default().fg(Color::DarkGray),
    )));
    if app.is_connecting() {
        lines.push(Line::from(Span::styled(
            "  …",
            Style::default().fg(Color::Yellow),
        )));
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_main(f: &mut Frame, app: &App) {
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(5), Constraint::Length(1)])
        .split(f.area());
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(30), Constraint::Min(30)])
        .split(outer[0]);

    draw_contacts(f, app, cols[0]);
    draw_chat(f, app, cols[1]);
    draw_status_bar(f, app, outer[1]);

    if let Some(ov) = &app.overlay {
        let area = cols[1];
        let h = (ov.lines.len() as u16 + 4).min(area.height);
        let rect = Rect {
            x: area.x + 1,
            y: area.y + 1,
            width: area.width.saturating_sub(2),
            height: h.min(area.height.saturating_sub(2)),
        };
        f.render_widget(Clear, rect);
        let block = title_block(&ov.title).title_bottom(Line::from(" Esc closes ").right_aligned());
        let lines: Vec<Line> = ov.lines.iter().map(|l| Line::from(l.as_str())).collect();
        f.render_widget(
            Paragraph::new(lines).block(block).wrap(Wrap { trim: false }),
            rect,
        );
    }

    draw_notices(f, app, cols[1]);
}

fn draw_contacts(f: &mut Frame, app: &App, area: Rect) {
    let m = &app.model;
    let rows = app.rows();
    let online = m.contacts.values().filter(|c| c.status.is_online()).count();
    let items: Vec<ListItem> = rows
        .iter()
        .map(|uin| {
            let (sym, color, name, note) = match m.contacts.get(uin) {
                Some(c) if !c.authorized => ("?", Color::DarkGray, c.nickname.clone(), " (auth)"),
                Some(c) => (
                    status_symbol(c.status),
                    status_color(c.status),
                    c.nickname.clone(),
                    "",
                ),
                None => ("·", Color::Gray, m.display_name(*uin), " (not in list)"),
            };
            let unread = m.unread(*uin);
            let typing = m.is_peer_typing(*uin);
            let mut spans = vec![
                Span::styled(format!(" {sym} "), Style::default().fg(color).bold()),
                Span::styled(
                    name,
                    if unread > 0 {
                        Style::default().fg(Color::White).bold()
                    } else {
                        Style::default().fg(Color::Gray)
                    },
                ),
                Span::styled(note, Style::default().fg(Color::DarkGray)),
            ];
            if typing {
                spans.push(Span::styled(" ✎", Style::default().fg(Color::Cyan)));
            }
            if unread > 0 {
                spans.push(Span::styled(
                    format!(" [{unread}]"),
                    Style::default().fg(Color::Black).bg(Color::Yellow),
                ));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();

    let mut block = title_block(&format!("Contacts {online}/{}", m.contacts.len()));
    if app.focus == Focus::Contacts {
        block = block.border_type(BorderType::Thick);
    }
    let auths = m.auth_requests.len();
    if auths > 0 {
        block = block.title_bottom(
            Line::from(Span::styled(
                format!(" {auths} auth request(s): press a "),
                Style::default().fg(Color::Black).bg(Color::Yellow),
            ))
            .left_aligned(),
        );
    }
    let mut state = ListState::default();
    if !rows.is_empty() {
        state.select(Some(app.selected.min(rows.len() - 1)));
    }
    let list = List::new(items)
        .block(block)
        .highlight_style(Style::default().bg(Color::Rgb(40, 70, 40)));
    f.render_stateful_widget(list, area, &mut state);
    if rows.is_empty() {
        let hint = Paragraph::new(vec![
            Line::from(""),
            Line::from(" Your list is empty."),
            Line::from(" /search <name> to find"),
            Line::from(" people, /add <uin> to"),
            Line::from(" add them."),
        ])
        .style(Style::default().fg(Color::DarkGray));
        let inner = Rect {
            x: area.x + 1,
            y: area.y + 1,
            width: area.width.saturating_sub(2),
            height: area.height.saturating_sub(2),
        };
        f.render_widget(hint, inner);
    }
}

/// Wraps `spans` (one logical line) to `width`, returning visual lines.
fn wrap_line(prefix: Vec<Span<'static>>, text: &str, style: Style, width: usize) -> Vec<Line<'static>> {
    let prefix_w: usize = prefix.iter().map(|s| s.content.width()).sum();
    let avail = width.saturating_sub(prefix_w).max(10);
    let mut out = Vec::new();
    let mut first = true;
    for para in text.split('\n') {
        let mut current = String::new();
        let mut cur_w = 0;
        let mut chunks: Vec<String> = Vec::new();
        for word in para.split_inclusive(' ') {
            let w = word.width();
            if cur_w + w > avail && !current.is_empty() {
                chunks.push(std::mem::take(&mut current));
                cur_w = 0;
            }
            if w > avail {
                // Hard-break very long words.
                for ch in word.chars() {
                    let cw = ch.to_string().width();
                    if cur_w + cw > avail {
                        chunks.push(std::mem::take(&mut current));
                        cur_w = 0;
                    }
                    current.push(ch);
                    cur_w += cw;
                }
            } else {
                current.push_str(word);
                cur_w += w;
            }
        }
        chunks.push(current);
        for chunk in chunks {
            let mut spans = if first {
                prefix.clone()
            } else {
                vec![Span::raw(" ".repeat(prefix_w))]
            };
            first = false;
            spans.push(Span::styled(chunk, style));
            out.push(Line::from(spans));
        }
    }
    out
}

fn draw_chat(f: &mut Frame, app: &App, area: Rect) {
    let m = &app.model;
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(3)])
        .split(area);

    let Some(peer) = app.current else {
        let block = title_block("ICQ Clone");
        let me = m.me.as_ref();
        let lines = vec![
            Line::from(""),
            Line::from(Span::styled(
                format!(
                    "  Welcome, {} (UIN {})",
                    me.map(|u| u.nickname.as_str()).unwrap_or(""),
                    me.map(|u| u.uin).unwrap_or(0)
                ),
                Style::default().fg(ACCENT).bold(),
            )),
            Line::from(""),
            Line::from("  Select a contact and press Enter to chat."),
            Line::from("  F1 or /help shows all commands."),
        ];
        f.render_widget(Paragraph::new(lines).block(block), rows[0]);
        draw_input(f, app, rows[1], None);
        return;
    };

    let status = if m.contacts.contains_key(&peer) {
        m.contact_status(peer)
    } else {
        Status::Offline
    };
    let mut title = vec![
        Span::styled(" ", Style::default()),
        Span::styled(
            status_symbol(status),
            Style::default().fg(status_color(status)).bold(),
        ),
        Span::styled(
            format!(" {} ({peer}) · {} ", m.display_name(peer), status.label()),
            Style::default().fg(ACCENT).bold(),
        ),
    ];
    if let Some(away) = m.contacts.get(&peer).and_then(|c| c.away_message.as_ref()) {
        title.push(Span::styled(
            format!("\"{away}\" "),
            Style::default().fg(Color::Yellow),
        ));
    }
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(ACCENT))
        .title(Line::from(title));
    if m.is_peer_typing(peer) {
        block = block.title_bottom(
            Line::from(Span::styled(
                format!(" {} is typing… ", m.display_name(peer)),
                Style::default().fg(Color::Cyan).italic(),
            ))
            .left_aligned(),
        );
    }
    let inner = block.inner(rows[0]);
    f.render_widget(block, rows[0]);

    let width = inner.width as usize;
    let my_name = m.me.as_ref().map(|u| u.nickname.clone()).unwrap_or_default();
    let peer_name = m.display_name(peer);
    let mut lines: Vec<Line> = Vec::new();
    if let Some(chat) = m.chats.get(&peer) {
        if chat.has_more_history {
            lines.push(Line::from(Span::styled(
                "  ↑ PgUp or /history for older messages",
                Style::default().fg(Color::DarkGray),
            )));
        }
        for l in &chat.lines {
            let time = Span::styled(
                format!("[{}] ", format_time(l.timestamp)),
                Style::default().fg(Color::DarkGray),
            );
            let (prefix, style) = match l.kind {
                LineKind::Incoming => (
                    vec![
                        time,
                        Span::styled(format!("{peer_name}: "), Style::default().fg(Color::LightBlue).bold()),
                    ],
                    Style::default().fg(Color::White),
                ),
                LineKind::Outgoing | LineKind::Pending => (
                    vec![
                        time,
                        Span::styled(format!("{my_name}: "), Style::default().fg(Color::LightRed).bold()),
                    ],
                    if l.kind == LineKind::Pending {
                        Style::default().fg(Color::DarkGray)
                    } else {
                        Style::default().fg(Color::White)
                    },
                ),
                LineKind::AutoReply => (
                    vec![
                        time,
                        Span::styled(
                            format!("{peer_name} (auto-reply): "),
                            Style::default().fg(Color::Yellow),
                        ),
                    ],
                    Style::default().fg(Color::Yellow).italic(),
                ),
                LineKind::System => (
                    vec![time, Span::styled("* ", Style::default().fg(Color::Magenta))],
                    Style::default().fg(Color::Magenta),
                ),
            };
            let mut text = l.text.clone();
            if l.offline {
                text.push_str("  (sent while you were offline)");
            }
            if l.queued {
                text.push_str("  (queued: will be delivered when they come online)");
            }
            lines.extend(wrap_line(prefix, &text, style, width));
        }
    }

    let height = inner.height as usize;
    let max_scroll = lines.len().saturating_sub(height);
    let scroll = app.scroll.min(max_scroll);
    let end = lines.len() - scroll;
    let start = end.saturating_sub(height);
    let visible: Vec<Line> = lines[start..end].to_vec();
    f.render_widget(Paragraph::new(visible), inner);
    draw_input(f, app, rows[1], Some(peer));
}

fn draw_input(f: &mut Frame, app: &App, area: Rect, peer: Option<u32>) {
    let focused = app.focus == Focus::Input;
    let mut block = title_block(match peer {
        Some(_) => "Message (Enter to send, /help for commands)",
        None => "Command",
    });
    if focused {
        block = block.border_type(BorderType::Thick);
    } else {
        block = block.border_style(Style::default().fg(Color::DarkGray));
    }
    let inner = block.inner(area);
    f.render_widget(block, area);
    let width = inner.width as usize;
    let before: String = app.input.chars().take(app.cursor).collect();
    let cursor_x = before.width();
    // Horizontal scroll so the cursor stays visible.
    let offset = cursor_x.saturating_sub(width.saturating_sub(1));
    let mut shown = String::new();
    let mut w = 0;
    for ch in app.input.chars() {
        let cw = ch.to_string().width();
        if w >= offset && w - offset + cw <= width {
            shown.push(ch);
        }
        w += cw;
    }
    f.render_widget(Paragraph::new(shown), inner);
    if focused {
        f.set_cursor_position((inner.x + (cursor_x - offset) as u16, inner.y));
    }
}

fn draw_status_bar(f: &mut Frame, app: &App, area: Rect) {
    let m = &app.model;
    let (sym, color, label) = (
        status_symbol(m.status),
        status_color(m.status),
        m.status.label(),
    );
    let me = m.me.as_ref();
    let mut spans = vec![
        Span::styled(format!(" {sym} "), Style::default().fg(color).bg(Color::Rgb(30, 30, 30)).bold()),
        Span::styled(
            format!(
                "{} ({}) · {label} ",
                me.map(|u| u.nickname.as_str()).unwrap_or("?"),
                me.map(|u| u.uin).unwrap_or(0)
            ),
            Style::default().fg(Color::White).bg(Color::Rgb(30, 30, 30)),
        ),
    ];
    let lock = match (&m.tls, m.phase) {
        (_, p) if p != Phase::LoggedIn => " offline ",
        (Some(_), _) => " 🔒 TLS ",
        (None, _) => " ⚠ unencrypted ",
    };
    spans.push(Span::styled(lock, Style::default().fg(Color::Gray)));
    let unread = m.total_unread();
    if unread > 0 {
        spans.push(Span::styled(
            format!(" {unread} unread "),
            Style::default().fg(Color::Black).bg(Color::Yellow),
        ));
    }
    let active = m
        .transfers
        .values()
        .filter(|t| !t.state.is_finished())
        .count();
    if active > 0 {
        spans.push(Span::styled(
            format!(" {active} transfer(s): t "),
            Style::default().fg(Color::Black).bg(Color::Cyan),
        ));
    }
    spans.push(Span::styled(
        "  Tab focus · F1 help · Ctrl+C quit",
        Style::default().fg(Color::DarkGray),
    ));
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_notices(f: &mut Frame, app: &App, area: Rect) {
    if app.notices.is_empty() {
        return;
    }
    let width = area.width.saturating_sub(4);
    let lines: Vec<Line> = app
        .notices
        .iter()
        .flat_map(|(n, _)| {
            let (text, style) = match n {
                Notice::Info(t) => (t, Style::default().fg(Color::Black).bg(Color::Rgb(170, 220, 170))),
                Notice::Error(t) => (t, Style::default().fg(Color::White).bg(Color::Rgb(170, 40, 40))),
            };
            wrap_line(vec![Span::styled(" ", style)], text, style, width as usize)
                .into_iter()
                .map(move |l| l.style(style))
        })
        .collect();
    let h = (lines.len() as u16).min(area.height.saturating_sub(4));
    let rect = Rect {
        x: area.x + 2,
        y: area.y + area.height.saturating_sub(h + 4),
        width,
        height: h,
    };
    f.render_widget(Clear, rect);
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Left), rect);
}
