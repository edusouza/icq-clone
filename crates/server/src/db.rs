//! SQLite persistence: accounts, contact lists, messages and pending
//! authorization requests.

use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use icq_protocol::{
    ChatMessage, Gender, ProfileUpdate, SearchQuery, Timestamp, Uin, UserInfo, UserSummary,
    FIRST_UIN,
};
use rusqlite::{params, Connection, OptionalExtension, Row};

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS users (
    uin           INTEGER PRIMARY KEY,
    password_hash TEXT    NOT NULL,
    nickname      TEXT    NOT NULL,
    first_name    TEXT    NOT NULL DEFAULT '',
    last_name     TEXT    NOT NULL DEFAULT '',
    email         TEXT    NOT NULL DEFAULT '',
    age           INTEGER,
    gender        TEXT,
    city          TEXT    NOT NULL DEFAULT '',
    country       TEXT    NOT NULL DEFAULT '',
    about         TEXT    NOT NULL DEFAULT '',
    require_auth  INTEGER NOT NULL DEFAULT 1,
    created_at    INTEGER NOT NULL,
    last_seen     INTEGER
);

CREATE TABLE IF NOT EXISTS contacts (
    owner      INTEGER NOT NULL REFERENCES users(uin) ON DELETE CASCADE,
    contact    INTEGER NOT NULL REFERENCES users(uin) ON DELETE CASCADE,
    authorized INTEGER NOT NULL DEFAULT 0,
    added_at   INTEGER NOT NULL,
    PRIMARY KEY (owner, contact)
);
CREATE INDEX IF NOT EXISTS contacts_by_contact ON contacts(contact);

CREATE TABLE IF NOT EXISTS messages (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    sender    INTEGER NOT NULL REFERENCES users(uin) ON DELETE CASCADE,
    recipient INTEGER NOT NULL REFERENCES users(uin) ON DELETE CASCADE,
    body      TEXT    NOT NULL,
    sent_at   INTEGER NOT NULL,
    delivered INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS messages_by_pair ON messages(sender, recipient, id);
CREATE INDEX IF NOT EXISTS messages_undelivered ON messages(recipient, delivered);

CREATE TABLE IF NOT EXISTS auth_requests (
    requester  INTEGER NOT NULL REFERENCES users(uin) ON DELETE CASCADE,
    target     INTEGER NOT NULL REFERENCES users(uin) ON DELETE CASCADE,
    message    TEXT    NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    PRIMARY KEY (requester, target)
);
"#;

/// Shared handle to the database. Queries run on the blocking thread pool.
#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        let conn = Connection::open(path)
            .with_context(|| format!("opening database {}", path.display()))?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Db> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Db> {
        conn.execute_batch(SCHEMA).context("creating schema")?;
        Ok(Db {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Runs `f` with exclusive access to the connection on a blocking thread.
    pub async fn call<F, R>(&self, f: F) -> Result<R>
    where
        F: FnOnce(&mut Connection) -> Result<R> + Send + 'static,
        R: Send + 'static,
    {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = conn.lock().unwrap_or_else(|p| p.into_inner());
            f(&mut guard)
        })
        .await
        .context("database task panicked")?
    }
}

pub fn now() -> Timestamp {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn gender_to_str(g: Option<Gender>) -> Option<&'static str> {
    g.map(|g| match g {
        Gender::Female => "female",
        Gender::Male => "male",
        Gender::Other => "other",
    })
}

fn gender_from_str(s: Option<String>) -> Option<Gender> {
    match s.as_deref() {
        Some("female") => Some(Gender::Female),
        Some("male") => Some(Gender::Male),
        Some("other") => Some(Gender::Other),
        _ => None,
    }
}

const USER_COLUMNS: &str =
    "uin, nickname, first_name, last_name, email, age, gender, city, country, about, require_auth";

fn user_from_row(row: &Row<'_>) -> rusqlite::Result<UserInfo> {
    Ok(UserInfo {
        uin: row.get(0)?,
        nickname: row.get(1)?,
        first_name: row.get(2)?,
        last_name: row.get(3)?,
        email: row.get(4)?,
        age: row.get(5)?,
        gender: gender_from_str(row.get(6)?),
        city: row.get(7)?,
        country: row.get(8)?,
        about: row.get(9)?,
        require_auth: row.get(10)?,
    })
}

fn message_from_row(row: &Row<'_>) -> rusqlite::Result<ChatMessage> {
    Ok(ChatMessage {
        id: row.get(0)?,
        from: row.get(1)?,
        to: row.get(2)?,
        text: row.get(3)?,
        timestamp: row.get(4)?,
    })
}

pub struct NewUser {
    pub password_hash: String,
    pub nickname: String,
    pub first_name: String,
    pub last_name: String,
    pub email: String,
}

pub fn create_user(c: &mut Connection, u: NewUser) -> Result<Uin> {
    let tx = c.transaction()?;
    let max: Option<Uin> = tx.query_row("SELECT MAX(uin) FROM users", [], |r| r.get(0))?;
    let uin = max.map_or(FIRST_UIN, |m| m + 1);
    tx.execute(
        "INSERT INTO users (uin, password_hash, nickname, first_name, last_name, email, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![uin, u.password_hash, u.nickname, u.first_name, u.last_name, u.email, now()],
    )?;
    tx.commit()?;
    Ok(uin)
}

pub fn password_hash(c: &Connection, uin: Uin) -> Result<Option<String>> {
    Ok(c
        .query_row(
            "SELECT password_hash FROM users WHERE uin = ?1",
            [uin],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn set_password_hash(c: &Connection, uin: Uin, hash: &str) -> Result<()> {
    c.execute(
        "UPDATE users SET password_hash = ?2 WHERE uin = ?1",
        params![uin, hash],
    )?;
    Ok(())
}

pub fn get_user(c: &Connection, uin: Uin) -> Result<Option<UserInfo>> {
    Ok(c
        .query_row(
            &format!("SELECT {USER_COLUMNS} FROM users WHERE uin = ?1"),
            [uin],
            user_from_row,
        )
        .optional()?)
}

pub fn summary(c: &Connection, uin: Uin) -> Result<Option<UserSummary>> {
    Ok(c
        .query_row("SELECT uin, nickname FROM users WHERE uin = ?1", [uin], |r| {
            Ok(UserSummary {
                uin: r.get(0)?,
                nickname: r.get(1)?,
            })
        })
        .optional()?)
}

pub fn update_profile(c: &Connection, uin: Uin, p: &ProfileUpdate) -> Result<()> {
    c.execute(
        "UPDATE users SET nickname = ?2, first_name = ?3, last_name = ?4, email = ?5, age = ?6,
                gender = ?7, city = ?8, country = ?9, about = ?10, require_auth = ?11
         WHERE uin = ?1",
        params![
            uin,
            p.nickname,
            p.first_name,
            p.last_name,
            p.email,
            p.age,
            gender_to_str(p.gender),
            p.city,
            p.country,
            p.about,
            p.require_auth
        ],
    )?;
    Ok(())
}

pub fn set_last_seen(c: &Connection, uin: Uin) -> Result<()> {
    c.execute(
        "UPDATE users SET last_seen = ?2 WHERE uin = ?1",
        params![uin, now()],
    )?;
    Ok(())
}

pub fn search(c: &Connection, q: &SearchQuery, limit: usize) -> Result<Vec<UserInfo>> {
    if let Some(uin) = q.uin {
        return Ok(get_user(c, uin)?.into_iter().collect());
    }
    let text = q.text.clone().unwrap_or_default();
    let pattern = format!(
        "%{}%",
        text.trim()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let mut stmt = c.prepare(&format!(
        "SELECT {USER_COLUMNS} FROM users
         WHERE nickname LIKE ?1 ESCAPE '\\' OR first_name LIKE ?1 ESCAPE '\\'
            OR last_name LIKE ?1 ESCAPE '\\' OR email LIKE ?1 ESCAPE '\\'
            OR (first_name || ' ' || last_name) LIKE ?1 ESCAPE '\\'
         ORDER BY uin LIMIT ?2"
    ))?;
    let rows = stmt
        .query_map(params![pattern, limit as i64], user_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// (contact uin, nickname, authorized) for every entry of `owner`'s list.
pub fn contacts_of(c: &Connection, owner: Uin) -> Result<Vec<(Uin, String, bool)>> {
    let mut stmt = c.prepare(
        "SELECT c.contact, u.nickname, c.authorized FROM contacts c
         JOIN users u ON u.uin = c.contact WHERE c.owner = ?1 ORDER BY u.nickname",
    )?;
    let rows = stmt
        .query_map([owner], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// (owner, authorized) for every user that has `uin` in their list.
pub fn watchers_of(c: &Connection, uin: Uin) -> Result<Vec<(Uin, bool)>> {
    let mut stmt = c.prepare("SELECT owner, authorized FROM contacts WHERE contact = ?1")?;
    let rows = stmt
        .query_map([uin], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Returns `Some(authorized)` if `contact` is in `owner`'s list.
pub fn contact_row(c: &Connection, owner: Uin, contact: Uin) -> Result<Option<bool>> {
    Ok(c
        .query_row(
            "SELECT authorized FROM contacts WHERE owner = ?1 AND contact = ?2",
            params![owner, contact],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn upsert_contact(c: &Connection, owner: Uin, contact: Uin, authorized: bool) -> Result<()> {
    c.execute(
        "INSERT INTO contacts (owner, contact, authorized, added_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(owner, contact) DO UPDATE SET authorized = MAX(authorized, excluded.authorized)",
        params![owner, contact, authorized, now()],
    )?;
    Ok(())
}

pub fn remove_contact(c: &Connection, owner: Uin, contact: Uin) -> Result<bool> {
    let n = c.execute(
        "DELETE FROM contacts WHERE owner = ?1 AND contact = ?2",
        params![owner, contact],
    )?;
    c.execute(
        "DELETE FROM auth_requests WHERE requester = ?1 AND target = ?2",
        params![owner, contact],
    )?;
    Ok(n > 0)
}

pub fn set_authorized(c: &Connection, owner: Uin, contact: Uin) -> Result<bool> {
    let n = c.execute(
        "UPDATE contacts SET authorized = 1 WHERE owner = ?1 AND contact = ?2",
        params![owner, contact],
    )?;
    Ok(n > 0)
}

pub fn add_auth_request(c: &Connection, requester: Uin, target: Uin, message: &str) -> Result<()> {
    c.execute(
        "INSERT INTO auth_requests (requester, target, message, created_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(requester, target) DO UPDATE SET message = excluded.message,
                                                      created_at = excluded.created_at",
        params![requester, target, message, now()],
    )?;
    Ok(())
}

/// Removes a pending request, returning whether one existed.
pub fn take_auth_request(c: &Connection, requester: Uin, target: Uin) -> Result<bool> {
    let n = c.execute(
        "DELETE FROM auth_requests WHERE requester = ?1 AND target = ?2",
        params![requester, target],
    )?;
    Ok(n > 0)
}

pub fn pending_auth_for(c: &Connection, target: Uin) -> Result<Vec<(UserSummary, String)>> {
    let mut stmt = c.prepare(
        "SELECT a.requester, u.nickname, a.message FROM auth_requests a
         JOIN users u ON u.uin = a.requester WHERE a.target = ?1 ORDER BY a.created_at",
    )?;
    let rows = stmt
        .query_map([target], |r| {
            Ok((
                UserSummary {
                    uin: r.get(0)?,
                    nickname: r.get(1)?,
                },
                r.get(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn store_message(
    c: &Connection,
    from: Uin,
    to: Uin,
    text: &str,
    delivered: bool,
) -> Result<ChatMessage> {
    let ts = now();
    c.execute(
        "INSERT INTO messages (sender, recipient, body, sent_at, delivered) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![from, to, text, ts, delivered],
    )?;
    Ok(ChatMessage {
        id: c.last_insert_rowid(),
        from,
        to,
        text: text.to_string(),
        timestamp: ts,
    })
}

/// Returns and marks as delivered every message queued for `uin`, together
/// with the sender's nickname.
pub fn take_undelivered(c: &mut Connection, uin: Uin) -> Result<Vec<(ChatMessage, String)>> {
    let tx = c.transaction()?;
    let rows = {
        let mut stmt = tx.prepare(
            "SELECT m.id, m.sender, m.recipient, m.body, m.sent_at, u.nickname FROM messages m
             JOIN users u ON u.uin = m.sender
             WHERE m.recipient = ?1 AND m.delivered = 0 ORDER BY m.id",
        )?;
        let rows = stmt
            .query_map([uin], |r| Ok((message_from_row(r)?, r.get(5)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    tx.execute(
        "UPDATE messages SET delivered = 1 WHERE recipient = ?1 AND delivered = 0",
        [uin],
    )?;
    tx.commit()?;
    Ok(rows)
}

/// Messages between `a` and `b`, oldest first, plus whether older ones exist.
pub fn history(
    c: &Connection,
    a: Uin,
    b: Uin,
    before_id: Option<i64>,
    limit: u32,
) -> Result<(Vec<ChatMessage>, bool)> {
    let limit = limit.clamp(1, 500) as i64;
    let mut stmt = c.prepare(
        "SELECT id, sender, recipient, body, sent_at FROM messages
         WHERE ((sender = ?1 AND recipient = ?2) OR (sender = ?2 AND recipient = ?1))
           AND id < ?3
         ORDER BY id DESC LIMIT ?4",
    )?;
    let mut rows = stmt
        .query_map(
            params![a, b, before_id.unwrap_or(i64::MAX), limit + 1],
            message_from_row,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let has_more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    rows.reverse();
    Ok((rows, has_more))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(c: &mut Connection, nick: &str) -> Uin {
        create_user(
            c,
            NewUser {
                password_hash: "x".into(),
                nickname: nick.into(),
                first_name: "First".into(),
                last_name: nick.into(),
                email: format!("{nick}@example.org"),
            },
        )
        .unwrap()
    }

    #[test]
    fn uins_are_sequential_and_history_pages() {
        let mut c = Connection::open_in_memory().unwrap();
        c.execute_batch(SCHEMA).unwrap();
        let a = user(&mut c, "alice");
        let b = user(&mut c, "bob");
        assert_eq!(a, FIRST_UIN);
        assert_eq!(b, FIRST_UIN + 1);

        for i in 0..5 {
            store_message(&c, a, b, &format!("m{i}"), false).unwrap();
        }
        let (page, more) = history(&c, b, a, None, 3).unwrap();
        assert!(more);
        assert_eq!(
            page.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            ["m2", "m3", "m4"]
        );
        let (page, more) = history(&c, a, b, Some(page[0].id), 3).unwrap();
        assert!(!more);
        assert_eq!(page.len(), 2);

        assert_eq!(take_undelivered(&mut c, b).unwrap().len(), 5);
        assert!(take_undelivered(&mut c, b).unwrap().is_empty());

        let found = search(
            &c,
            &SearchQuery {
                text: Some("ALI".into()),
                ..Default::default()
            },
            10,
        )
        .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].uin, a);
    }
}
