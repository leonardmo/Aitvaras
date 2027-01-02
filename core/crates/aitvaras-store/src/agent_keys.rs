//! The agents' own SSH keys (D48, `docs/features/areas.md`): which approval
//! keys count, for which servers they are, and the approvals this device holds.
//!
//! The first two are the user's, on all devices. A device says them in a
//! signed [`Statement`] in the op log, which any device that syncs can write
//! to, so each one checks for itself ([`WriteCtx::settle_agent_keys`]):
//!
//! - Only a device with a screen that the user accepted says anything here.
//! - The first approval key counts at once. Each later one, and a new one of
//!   the same device, counts when a device whose key counts confirms it, with
//!   that key's own signature: the user's finger was there.
//! - A server's ID is made from its user and host keys. Its entry is from the
//!   device that made it, and nobody else changes what it is called or where
//!   it is.
//!
//! Nothing a removed device said or approved counts, from the moment this
//! device knows of the removal.

use std::collections::BTreeSet;

use aitvaras_model::{
    ApprovalScope, ChatId, DecidedBy, InvocationId, Outcome, Provenance, Risk, Trigger,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::accepted::{DeviceRole, accepted, clean_name, hex, unhex};
use crate::activity::{self, NewActivity};
use crate::devices::{self, Standing};
use crate::error::StoreError;
use crate::ops::{EntityKind, field};
use crate::store::{Change, WriteCtx};

/// An approval and its end, in the activity log.
pub const AGENTS_KEY_TOOL: &str = "servers.agents_key";

/// The most servers kept, so that no device fills another one's list.
const MOST_SERVERS: usize = 500;
/// How far ahead of this device's clock a statement may be.
const AHEAD_MS: u64 = 24 * 60 * 60 * 1000;

/// A server set up for the agents' keys.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentServer {
    pub id: String,
    pub name: String,
    pub account: String,
    pub address: String,
    pub port: u16,
    /// Its host keys, as `type base64`.
    pub keys: BTreeSet<String>,
}

/// How agents use a server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    /// Whether they sign in with their own key, and not with the user's.
    pub agents_key: bool,
    /// How long one approval is. `None`: until the user turns it off.
    pub seconds: Option<u64>,
    /// Whether each use tells the user.
    pub notify: bool,
}

/// What a device says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "says")]
pub enum Says {
    /// The signer's own approval key, or that it has none any more.
    Key {
        key: Option<String>,
    },
    /// The user said on the signer that `key` of `device` may approve, too.
    Confirm {
        device: String,
        key: String,
        /// By the signer's approval key, over [`confirmation`]. Hex.
        proof: String,
    },
    Server {
        server: AgentServer,
        gone: bool,
    },
    Choice {
        server: String,
        choice: Choice,
    },
}

/// [`Says`], signed with a device's key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Statement {
    pub says: Says,
    /// Its mesh ID.
    pub signer: String,
    pub at_ms: u64,
    /// The signer's certificate and signature, hex.
    pub cert: String,
    pub sig: String,
}

/// The checks that need keys, which the store doesn't know.
pub trait Checks {
    /// Whether the device `signer` signed `message`.
    fn device(&self, signer: &str, cert: &[u8], message: &[u8], sig: &[u8]) -> bool;
    /// Whether the approval key `key` signed `message`.
    fn approval(&self, key: &str, message: &[u8], sig: &[u8]) -> bool;
    /// Whether `key` is an approval key as Aitvaras writes them.
    fn is_key(&self, key: &str) -> bool;
    /// Whether `server` is whole and its ID is the one of its user and keys.
    fn server(&self, server: &AgentServer) -> bool;
}

/// What an approval key signs to let another one approve, too. No
/// certificate starts like this.
pub fn confirmation(device: &str, key: &str) -> Vec<u8> {
    let mut out = b"aitvaras/approval-key/1\0".to_vec();
    out.extend(
        serde_json::json!([device.to_ascii_lowercase(), key])
            .to_string()
            .into_bytes(),
    );
    out
}

impl Statement {
    /// Still to be signed with [`Statement::sign_with`].
    pub fn new(says: Says, signer: &str, at_ms: u64) -> Self {
        Statement {
            says,
            signer: signer.to_ascii_lowercase(),
            at_ms,
            cert: String::new(),
            sig: String::new(),
        }
    }

    /// What is signed: a tag of its own, so the signature is good for nothing
    /// else, then everything.
    pub fn message(&self) -> Result<Vec<u8>, StoreError> {
        let mut out = b"aitvaras/agent-keys/1\0".to_vec();
        out.extend(serde_json::to_vec(&(&self.says, &self.signer, self.at_ms))?);
        Ok(out)
    }

    #[must_use]
    pub fn sign_with(mut self, cert: &[u8], sig: &[u8]) -> Self {
        self.cert = hex(cert);
        self.sig = hex(sig);
        self
    }

    pub fn holds(&self, checks: &dyn Checks) -> bool {
        let (Some(cert), Some(sig), Ok(message)) =
            (unhex(&self.cert), unhex(&self.sig), self.message())
        else {
            return false;
        };
        let fine = match &self.says {
            Says::Key { key } => key.as_deref().is_none_or(|key| checks.is_key(key)),
            Says::Confirm { key, .. } => checks.is_key(key),
            Says::Server { server, .. } => {
                !server.name.is_empty()
                    && server.name == clean_name(&server.name)
                    && checks.server(server)
            }
            Says::Choice { choice, .. } => choice.seconds.is_none_or(|s| i64::try_from(s).is_ok()),
        };
        fine && checks.device(&self.signer, &cert, &message, &sig)
    }

    /// Its place in the op log: the newest word of a device about a thing.
    pub fn entity(&self) -> Uuid {
        let (kind, about) = match &self.says {
            Says::Key { .. } => ("key", ""),
            Says::Confirm { device, .. } => ("confirm", device.as_str()),
            Says::Server { server, .. } => ("server", server.id.as_str()),
            Says::Choice { server, .. } => ("choice", server.as_str()),
        };
        let mut hash = Sha256::new();
        hash.update(b"aitvaras/agent-keys\0");
        for part in [kind, about, &self.signer] {
            hash.update(part.as_bytes());
            hash.update([0]);
        }
        let digest = hash.finalize();
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        uuid::Builder::from_custom_bytes(bytes).into_uuid()
    }
}

/// A device's approval key as this one knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalKey {
    pub device: String,
    pub key: String,
    /// Otherwise an approval device still has to confirm it.
    pub counts: bool,
}

/// Whether `device` may say anything here: the user's, with a screen.
fn speaks(conn: &Connection, device: &str) -> Result<bool, StoreError> {
    Ok(devices::standing(conn, device)? == Standing::Paired
        && accepted(conn, device)?.and_then(|d| d.role) == Some(DeviceRole::Screen))
}

/// The approval keys of the user's devices, also those that wait.
pub fn approval_keys(conn: &Connection) -> Result<Vec<ApprovalKey>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT device, key, counts FROM approval_keys WHERE key IS NOT NULL
         ORDER BY at_ms, device",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(ApprovalKey {
            device: row.get(0)?,
            key: row.get(1)?,
            counts: row.get(2)?,
        })
    })?;
    let mut keys = Vec::new();
    for key in rows {
        let key = key?;
        if speaks(conn, &key.device)? {
            keys.push(key);
        }
    }
    Ok(keys)
}

/// Whether an approval by `device` with `key` counts now.
fn counts(conn: &Connection, device: &str, key: &str) -> Result<bool, StoreError> {
    let keys = approval_keys(conn)?;
    Ok(keys
        .iter()
        .any(|known| known.counts && known.device == device && known.key == key))
}

fn server_row(row: &Row<'_>) -> rusqlite::Result<(AgentServer, String)> {
    Ok((
        AgentServer {
            id: row.get(0)?,
            name: row.get(1)?,
            account: row.get(2)?,
            address: row.get(3)?,
            port: row.get(4)?,
            keys: BTreeSet::new(),
        },
        row.get(5)?,
    ))
}

/// The servers set up for the agents' keys, by name.
pub fn servers(conn: &Connection) -> Result<Vec<AgentServer>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT id, name, account, address, port, keys FROM agent_servers
         WHERE gone = 0 ORDER BY name, id",
    )?;
    let mut servers = Vec::new();
    for row in statement.query_map([], server_row)? {
        let (server, keys) = row?;
        let keys = serde_json::from_str(&keys)?;
        servers.push(AgentServer { keys, ..server });
    }
    Ok(servers)
}

pub fn server(conn: &Connection, id: &str) -> Result<Option<AgentServer>, StoreError> {
    Ok(servers(conn)?.into_iter().find(|server| server.id == id))
}

/// What the user chose for the server `id`, if it is set up at all.
pub fn choice(conn: &Connection, id: &str) -> Result<Option<Choice>, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT agents_key, seconds, notify FROM agent_server_choices
             WHERE server = ?1
               AND EXISTS (SELECT 1 FROM agent_servers WHERE id = ?1 AND gone = 0)",
        )?
        .query_row([id], |row| {
            Ok(Choice {
                agents_key: row.get(0)?,
                seconds: row
                    .get::<_, Option<i64>>(1)?
                    .and_then(|seconds| u64::try_from(seconds).ok()),
                notify: row.get(2)?,
            })
        })
        .optional()?)
}

/// Whether agents use their own key on any server.
pub fn any_in_use(conn: &Connection) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM agent_server_choices JOIN agent_servers ON id = server
             WHERE agents_key = 1 AND gone = 0",
        )?
        .exists([])?)
}

/// An approval for one chat and server that this device holds.
#[derive(Clone, PartialEq, Eq)]
pub struct Held {
    /// The request it answers.
    pub number: String,
    pub chat: ChatId,
    /// The name the chat knows the server by, and the place it is bound to.
    pub server: String,
    pub place: String,
    pub certificate: String,
    pub login: String,
    /// The device that approved it, and with which key.
    pub approver: String,
    pub approver_key: String,
    /// Seconds since 1970.
    pub ends: u64,
    pub command: Option<String>,
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Held")
            .field("number", &self.number)
            .field("ends", &self.ends)
            .finish_non_exhaustive()
    }
}

/// The approvals of `chat` for `server` that count at `now` (seconds) with the
/// login key `login`, the longest first.
pub fn held(
    conn: &Connection,
    chat: ChatId,
    server: &str,
    login: &str,
    now: u64,
) -> Result<Vec<Held>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT number, place, certificate, approver, approver_key, ends, command
         FROM agent_certificates
         WHERE chat = ?1 AND server = ?2 AND login = ?3 AND ends > ?4
         ORDER BY ends DESC, number",
    )?;
    let rows = statement.query_map(
        params![chat.as_bytes().as_slice(), server, login, seconds(now)],
        |row| {
            Ok(Held {
                number: row.get(0)?,
                chat,
                server: server.to_owned(),
                place: row.get(1)?,
                certificate: row.get(2)?,
                login: login.to_owned(),
                approver: row.get(3)?,
                approver_key: row.get(4)?,
                ends: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
                command: row.get(6)?,
            })
        },
    )?;
    let mut found = Vec::new();
    for one in rows {
        let one = one?;
        if counts(conn, &one.approver, &one.approver_key)? {
            found.push(one);
        }
    }
    Ok(found)
}

/// Whether an approval that is in use still counts. One for a single command
/// is used up by then.
pub fn stands(conn: &Connection, held: &Held, now: u64) -> Result<bool, StoreError> {
    let there = held.command.is_some()
        || conn
            .prepare_cached("SELECT 1 FROM agent_certificates WHERE number = ?1")?
            .exists([&held.number])?;
    Ok(there && held.ends > now && counts(conn, &held.approver, &held.approver_key)?)
}

fn seconds(time: u64) -> i64 {
    i64::try_from(time).unwrap_or(i64::MAX)
}

/// Keeps an approval that was checked. One for a time takes the place of the
/// chat's earlier one. Refused when its approver doesn't count (any more).
pub fn hold(ctx: &mut WriteCtx<'_>, held: &Held) -> Result<(), StoreError> {
    if !counts(ctx.conn(), &held.approver, &held.approver_key)? {
        return Err(StoreError::Refused("this approval key doesn't count"));
    }
    end_over(ctx)?;
    let chat = held.chat.as_bytes().as_slice();
    if held.command.is_none() {
        ctx.conn().execute(
            "DELETE FROM agent_certificates
             WHERE chat = ?1 AND server = ?2 AND command IS NULL",
            params![chat, held.server],
        )?;
    }
    let count = ctx.conn().execute(
        "INSERT INTO agent_certificates
             (number, chat, server, place, certificate, login, approver,
              approver_key, ends, command)
         SELECT ?1, id, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10 FROM chats
         WHERE id = ?2 AND NOT archived AND arriving IS NULL AND status != 'moving'",
        params![
            held.number,
            chat,
            held.server,
            held.place,
            held.certificate,
            held.login,
            held.approver,
            held.approver_key,
            seconds(held.ends),
            held.command,
        ],
    )?;
    if count == 0 {
        return Err(StoreError::NotFound("editable chat"));
    }
    let by = match accepted(ctx.conn(), &held.approver)? {
        Some(device) if !device.name.is_empty() => format!(", approved on {}", device.name),
        _ => String::new(),
    };
    let minutes = held.ends.saturating_sub(ctx.now_ms() / 1000).div_ceil(60);
    let what = match &held.command {
        Some(_) => "for one command".to_owned(),
        None if minutes >= 60 => format!("for {} h", minutes.div_ceil(60)),
        None => format!("for {minutes} min"),
    };
    log(ctx, held.chat, &held.server, &format!("{what}{by}"))?;
    changed(ctx, held.chat);
    Ok(())
}

fn changed(ctx: &mut WriteCtx<'_>, chat: ChatId) {
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(chat));
}

/// Writes an approval or its end into the activity log. Never the certificate.
fn log(ctx: &mut WriteCtx<'_>, chat: ChatId, server: &str, what: &str) -> Result<(), StoreError> {
    let entry = NewActivity {
        invocation: InvocationId::new(ctx.ids()),
        project: crate::chats::get(ctx.conn(), chat)?.map(|chat| chat.project),
        tool: AGENTS_KEY_TOOL.into(),
        risk: Risk::Confirmable,
        summary: format!("Agents' key for {server}: {what}"),
        detail: None,
        warnings: Vec::new(),
        outcome: Outcome::Succeeded {
            decided_by: DecidedBy::User {
                scope: ApprovalScope::Once,
            },
        },
        provenance: Provenance {
            chat: Some(chat),
            trigger: Trigger::User,
            ..Provenance::default()
        },
    };
    activity::append(ctx, entry)?;
    Ok(())
}

/// Whether [`end_over`] has anything to do.
pub fn any_over(conn: &Connection, now: u64) -> Result<bool, StoreError> {
    Ok(!over(conn, now)?.is_empty())
}

type Row3 = (String, ChatId, String, bool);

/// The approvals that don't count any more: their time is over, or their
/// approver was removed or has another key.
fn over(conn: &Connection, now: u64) -> Result<Vec<(Row3, &'static str)>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT number, chat, server, command IS NULL, ends, approver, approver_key
         FROM agent_certificates",
    )?;
    let rows = statement.query_map([], |row| {
        let chat = ChatId(Uuid::from_bytes(row.get(1)?));
        let one: Row3 = (row.get(0)?, chat, row.get(2)?, row.get(3)?);
        Ok((one, row.get::<_, i64>(4)?, row.get(5)?, row.get(6)?))
    })?;
    let mut over = Vec::new();
    for row in rows {
        let (one, ends, approver, key): (_, _, String, String) = row?;
        if ends <= seconds(now) {
            over.push((one, "its time is over"));
        } else if !counts(conn, &approver, &key)? {
            over.push((one, "the device that approved it doesn't count any more"));
        }
    }
    Ok(over)
}

/// Deletes the approvals that don't count any more.
pub fn end_over(ctx: &mut WriteCtx<'_>) -> Result<(), StoreError> {
    let now = ctx.now_ms() / 1000;
    for ((number, chat, server, for_time), why) in over(ctx.conn(), now)? {
        use_up(ctx, &number)?;
        if for_time {
            log(ctx, chat, &server, &format!("ended, {why}"))?;
        }
        changed(ctx, chat);
    }
    Ok(())
}

/// Takes the approval `number` for its one use. Returns whether it was there:
/// of two that try, one gets it.
pub fn use_up(ctx: &mut WriteCtx<'_>, number: &str) -> Result<bool, StoreError> {
    Ok(ctx
        .conn()
        .execute("DELETE FROM agent_certificates WHERE number = ?1", [number])?
        > 0)
}

/// Deletes the approvals of `chat`, for one server or for all.
pub(crate) fn drop_certificates(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    server: Option<&str>,
) -> Result<(), StoreError> {
    let ended: Vec<(String, bool)> = {
        let mut statement = ctx.conn().prepare_cached(
            "DELETE FROM agent_certificates WHERE chat = ?1 AND (?2 IS NULL OR server = ?2)
             RETURNING server, command IS NULL",
        )?;
        let rows = statement.query_map(params![chat.as_bytes().as_slice(), server], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        rows.collect::<Result<_, _>>()?
    };
    for (server, for_time) in ended {
        if for_time {
            log(ctx, chat, &server, "ended")?;
        }
        changed(ctx, chat);
    }
    Ok(())
}

/// What a chat's key button shows: the approvals for a time on this device,
/// each with its end (seconds) and the device that approved it.
pub fn in_use(
    conn: &Connection,
    chat: ChatId,
    now: u64,
) -> Result<Vec<(String, u64, String)>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT server, ends, approver, approver_key FROM agent_certificates
         WHERE chat = ?1 AND ends > ?2 AND command IS NULL ORDER BY server",
    )?;
    let rows = statement.query_map(params![chat.as_bytes().as_slice(), seconds(now)], |row| {
        Ok((row.get(0)?, row.get::<_, i64>(1)?, row.get(2)?, row.get(3)?))
    })?;
    let mut found = Vec::new();
    for row in rows {
        let (server, ends, approver, key): (_, _, String, String) = row?;
        if counts(conn, &approver, &key)? {
            let by = accepted(conn, &approver)?.map(|device| device.name);
            let ends = u64::try_from(ends).unwrap_or(0);
            found.push((server, ends, by.unwrap_or_default()));
        }
    }
    Ok(found)
}

/// This device has a new mesh key: what the old one checked is gone.
pub(crate) fn forget_devices(ctx: &mut WriteCtx<'_>) -> Result<(), StoreError> {
    for table in [
        "approval_keys",
        "agent_servers",
        "agent_server_choices",
        "agent_certificates",
        "agent_key_words",
    ] {
        ctx.conn().execute(&format!("DELETE FROM {table}"), [])?;
    }
    Ok(())
}

/// When the newest word about the same thing was, as far as this device took
/// it. A confirmation has none.
fn taken_at(conn: &Connection, says: &Says, signer: &str) -> Result<Option<u64>, StoreError> {
    let (sql, id) = match says {
        Says::Key { .. } => ("SELECT at_ms FROM approval_keys WHERE device = ?1", signer),
        Says::Server { server, .. } => (
            "SELECT at_ms FROM agent_servers WHERE id = ?1",
            server.id.as_str(),
        ),
        Says::Choice { server, .. } => (
            "SELECT at_ms FROM agent_server_choices WHERE server = ?1",
            server.as_str(),
        ),
        Says::Confirm { .. } => return Ok(None),
    };
    let at: Option<i64> = conn
        .prepare_cached(sql)?
        .query_row([id], |row| row.get(0))
        .optional()?;
    Ok(at.and_then(|at| u64::try_from(at).ok()))
}

/// The time for a new word of `signer`, so that it counts after the last.
pub fn next_at(
    conn: &Connection,
    says: &Says,
    signer: &str,
    now_ms: u64,
) -> Result<u64, StoreError> {
    let last = taken_at(conn, says, signer)?;
    Ok(last.map_or(now_ms, |last| now_ms.max(last.saturating_add(1))))
}

impl WriteCtx<'_> {
    /// Passes what this device says on to the others. It counts here like
    /// everywhere, with [`Self::settle_agent_keys`].
    pub fn say_about_agent_keys(&mut self, statement: &Statement) -> Result<(), StoreError> {
        let entity = statement.entity();
        self.conn().execute(
            "INSERT INTO agent_key_words (entity, statement) VALUES (?1, ?2)
             ON CONFLICT (entity) DO UPDATE SET statement = excluded.statement",
            params![
                entity.as_bytes().as_slice(),
                serde_json::to_string(statement)?
            ],
        )?;
        self.local_op(
            EntityKind::ToolMark,
            entity,
            field::AGENT_KEYS,
            serde_json::to_value(statement)?,
        )?;
        Ok(())
    }

    /// Says again what this device said and another one wrote over. Nobody
    /// gets their own word in that way, but a server could keep the others from
    /// hearing that a key was turned off. One that does it again and again is
    /// only stopped by removing it.
    fn repeat_own_words(&mut self) -> Result<(), StoreError> {
        let lost: Vec<(Vec<u8>, String)> = {
            let mut statement = self.conn().prepare_cached(
                "SELECT entity, statement FROM agent_key_words AS own
                 WHERE NOT EXISTS (
                     SELECT 1 FROM registers
                     WHERE kind = 'toolMark' AND field = ?1 AND entity = own.entity
                       AND json_extract(value, '$.sig') = json_extract(own.statement, '$.sig'))",
            )?;
            let rows =
                statement.query_map([field::AGENT_KEYS], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect::<Result<_, _>>()?
        };
        for (entity, statement) in lost {
            let entity = Uuid::from_slice(&entity)
                .map_err(|_| StoreError::Corrupt("a statement's place".into()))?;
            let statement = serde_json::from_str(&statement)?;
            self.local_op(EntityKind::ToolMark, entity, field::AGENT_KEYS, statement)?;
        }
        Ok(())
    }

    /// Takes what the user's devices said since the last time. After every
    /// sync, and after a device was accepted.
    pub fn settle_agent_keys(&mut self, checks: &dyn Checks) -> Result<(), StoreError> {
        self.repeat_own_words()?;
        let latest = self.now_ms().saturating_add(AHEAD_MS);
        let mut said: Vec<Statement> = Vec::new();
        for text in self.said_about_agent_keys()? {
            // Any syncing device can write here: what isn't a statement is
            // skipped.
            if let Ok(statement) = serde_json::from_str::<Statement>(&text)
                && statement.at_ms <= latest
                && speaks(self.conn(), &statement.signer)?
                && self.is_news(&statement)?
                && statement.holds(checks)
            {
                said.push(statement);
            }
        }
        said.sort_by(|a, b| (a.at_ms, &a.signer).cmp(&(b.at_ms, &b.signer)));
        let mut changed = false;
        for statement in &said {
            changed |= match &statement.says {
                Says::Key { key } => self.take_key(statement, key.as_deref())?,
                Says::Server { server, gone } => self.take_server(statement, server, *gone)?,
                Says::Choice { server, choice } => self.take_choice(statement, server, choice)?,
                Says::Confirm { .. } => false,
            };
        }
        while self.confirm_next(&said, checks)? {
            changed = true;
        }
        if changed {
            self.changed(Change::Devices);
        }
        Ok(())
    }

    fn said_about_agent_keys(&self) -> Result<Vec<String>, StoreError> {
        let mut statement = self
            .conn()
            .prepare_cached("SELECT value FROM registers WHERE kind = 'toolMark' AND field = ?1")?;
        let rows = statement.query_map([field::AGENT_KEYS], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether a statement could still change something, before its signature
    /// is checked.
    fn is_news(&self, statement: &Statement) -> Result<bool, StoreError> {
        let conn = self.conn();
        if let Says::Confirm { device, key, .. } = &statement.says {
            return Ok(!counts(conn, device, key)?);
        }
        let last = taken_at(conn, &statement.says, &statement.signer)?;
        Ok(last.is_none_or(|last| statement.at_ms > last))
    }

    fn take_key(&mut self, by: &Statement, key: Option<&str>) -> Result<bool, StoreError> {
        // The same key again keeps what it has.
        Ok(self.conn().execute(
            "INSERT INTO approval_keys (device, key, counts, at_ms) VALUES (?1, ?2, 0, ?3)
             ON CONFLICT (device) DO UPDATE SET
                 counts = CASE WHEN key IS excluded.key THEN counts ELSE 0 END,
                 key = excluded.key, at_ms = excluded.at_ms
             WHERE excluded.at_ms > at_ms",
            params![by.signer, key, seconds(by.at_ms)],
        )? > 0)
    }

    fn take_server(
        &mut self,
        by: &Statement,
        server: &AgentServer,
        gone: bool,
    ) -> Result<bool, StoreError> {
        let known = servers(self.conn())?;
        // Two servers never go by one name: the user couldn't tell them apart.
        let taken = known
            .iter()
            .any(|one| one.id != server.id && one.name.eq_ignore_ascii_case(&server.name));
        let full = known.len() >= MOST_SERVERS && !known.iter().any(|one| one.id == server.id);
        if !gone && (taken || full) {
            return Ok(false);
        }
        // Once its entry is gone, any of the user's devices may add it anew.
        Ok(self.conn().execute(
            "INSERT INTO agent_servers
                 (id, name, account, address, port, keys, signer, at_ms, gone)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT (id) DO UPDATE SET
                 name = excluded.name, address = excluded.address, port = excluded.port,
                 signer = excluded.signer, at_ms = excluded.at_ms, gone = excluded.gone
             WHERE excluded.at_ms > at_ms AND (signer = excluded.signer OR gone = 1)",
            params![
                server.id,
                server.name,
                server.account,
                server.address,
                server.port,
                serde_json::to_string(&server.keys)?,
                by.signer,
                seconds(by.at_ms),
                gone,
            ],
        )? > 0)
    }

    fn take_choice(
        &mut self,
        by: &Statement,
        server: &str,
        choice: &Choice,
    ) -> Result<bool, StoreError> {
        Ok(self.conn().execute(
            "INSERT INTO agent_server_choices (server, agents_key, seconds, notify, at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (server) DO UPDATE SET
                 agents_key = excluded.agents_key, seconds = excluded.seconds,
                 notify = excluded.notify, at_ms = excluded.at_ms
             WHERE excluded.at_ms > at_ms",
            params![
                server,
                choice.agents_key,
                choice.seconds.map(seconds),
                choice.notify,
                seconds(by.at_ms),
            ],
        )? > 0)
    }

    /// Lets the next waiting key count, if one may.
    fn confirm_next(
        &mut self,
        said: &[Statement],
        checks: &dyn Checks,
    ) -> Result<bool, StoreError> {
        let keys = approval_keys(self.conn())?;
        let waiting = || keys.iter().filter(|key| !key.counts);
        let next = if keys.iter().any(|key| key.counts) {
            waiting().find(|new| {
                said.iter().any(|statement| {
                    let Says::Confirm { device, key, proof } = &statement.says else {
                        return false;
                    };
                    let by = keys
                        .iter()
                        .find(|one| one.counts && one.device == statement.signer);
                    (device, key) == (&new.device, &new.key)
                        && by.zip(unhex(proof)).is_some_and(|(by, proof)| {
                            checks.approval(&by.key, &confirmation(device, key), &proof)
                        })
                })
            })
        } else {
            // Nobody is there to confirm it: the user's first one.
            waiting().next()
        };
        let Some(next) = next else {
            return Ok(false);
        };
        self.conn().execute(
            "UPDATE approval_keys SET counts = 1 WHERE device = ?1",
            [&next.device],
        )?;
        Ok(true)
    }
}
