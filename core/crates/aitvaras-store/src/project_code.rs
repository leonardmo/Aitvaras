//! The code of git projects on this device (projects.md, "The code on each
//! device"): how the folder here stands, whether its download was asked
//! for, and which other devices may get the code from here. Per device,
//! never replicated: a synced change can't start a download.

use aitvaras_model::{ChatId, ProjectId};
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::StoreError;
use crate::store::{Change, WriteCtx};

/// How a project's folder on this device stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeState {
    /// Chats can start.
    Ready,
    Downloading,
    /// The server that has the repository doesn't let this device read it.
    NeedsSignIn,
    /// Empty, and nothing is on its way.
    FolderEmpty,
    /// Only another device has the code, and none that gives it is online.
    WaitingForDevice,
    /// Files that aren't the project's repository.
    OtherFiles,
    /// The folder lies in another project's repository.
    InsideRepository,
    /// The download failed; it can be tried again.
    Failed,
}

impl CodeState {
    fn as_str(self) -> &'static str {
        match self {
            CodeState::Ready => "ready",
            CodeState::Downloading => "downloading",
            CodeState::NeedsSignIn => "needsSignIn",
            CodeState::FolderEmpty => "folderEmpty",
            CodeState::WaitingForDevice => "waitingForDevice",
            CodeState::OtherFiles => "otherFiles",
            CodeState::InsideRepository => "insideRepository",
            CodeState::Failed => "failed",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [
            CodeState::Ready,
            CodeState::Downloading,
            CodeState::NeedsSignIn,
            CodeState::FolderEmpty,
            CodeState::WaitingForDevice,
            CodeState::OtherFiles,
            CodeState::InsideRepository,
            CodeState::Failed,
        ]
        .into_iter()
        .find(|state| state.as_str() == text)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    pub state: CodeState,
    pub problem: String,
    /// The download was asked for and isn't done.
    pub wanted: bool,
    pub asked_by: Option<String>,
    /// What was asked for is a copy of the files from the device that has
    /// them, not a git download.
    pub files: bool,
}

fn project_of(bytes: &[u8]) -> Result<ProjectId, StoreError> {
    <[u8; 16]>::try_from(bytes)
        .map(|bytes| ProjectId(uuid::Uuid::from_bytes(bytes)))
        .map_err(|_| StoreError::Corrupt("project id".into()))
}

pub fn get(conn: &Connection, project: ProjectId) -> Result<Option<Code>, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT state, problem, wanted, asked_by, files FROM project_code WHERE project = ?1",
        )?
        .query_row([project.as_bytes().as_slice()], |row| {
            Ok(Code {
                state: CodeState::parse(&row.get::<_, String>(0)?).unwrap_or(CodeState::Failed),
                problem: row.get(1)?,
                wanted: row.get(2)?,
                asked_by: row.get(3)?,
                files: row.get(4)?,
            })
        })
        .optional()?)
}

/// Keeps how the folder stands. A state that is no longer on its way to
/// [`CodeState::Ready`] by itself also ends what was asked for.
pub fn set(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    state: CodeState,
    problem: &str,
    wanted: bool,
) -> Result<(), StoreError> {
    let changed = ctx.conn().execute(
        "INSERT INTO project_code (project, state, problem, wanted) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (project) DO UPDATE SET state = excluded.state, \
         problem = excluded.problem, wanted = excluded.wanted, \
         asked_by = CASE excluded.wanted WHEN 1 THEN asked_by END \
         WHERE state != excluded.state OR problem != excluded.problem \
         OR wanted != excluded.wanted",
        params![
            project.as_bytes().as_slice(),
            state.as_str(),
            problem,
            wanted
        ],
    )?;
    if changed > 0 {
        ctx.changed(Change::Projects);
    }
    Ok(())
}

/// How a download that was asked for goes. Does nothing once it no longer
/// is, so its end never asks for it again.
pub fn progress(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    state: CodeState,
    problem: &str,
    wanted: bool,
) -> Result<(), StoreError> {
    if get(ctx.conn(), project)?.is_some_and(|code| code.wanted) {
        set(ctx, project, state, problem, wanted)?;
    }
    Ok(())
}

/// The user here, or `by`, which may use this device, wants the code here;
/// with `files`, a copy of the files from the device that has them.
pub fn want(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    by: Option<&str>,
    files: bool,
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT INTO project_code (project, state, wanted, asked_by, files) \
         VALUES (?1, ?2, 1, ?3, ?4) \
         ON CONFLICT (project) DO UPDATE SET state = excluded.state, problem = '', wanted = 1, \
         asked_by = CASE WHEN wanted = 1 AND files = excluded.files AND asked_by IS NULL \
         THEN NULL ELSE excluded.asked_by END, files = excluded.files",
        params![
            project.as_bytes().as_slice(),
            CodeState::Downloading.as_str(),
            by,
            files
        ],
    )?;
    ctx.changed(Change::Projects);
    Ok(())
}

/// The project has no folder here any more.
pub fn clear(ctx: &mut WriteCtx<'_>, project: ProjectId) -> Result<(), StoreError> {
    let gone = ctx.conn().execute(
        "DELETE FROM project_code WHERE project = ?1",
        [project.as_bytes().as_slice()],
    )?;
    if gone > 0 {
        ctx.changed(Change::Projects);
    }
    Ok(())
}

/// The projects with a folder here, or with a state left from one.
pub fn with_folder(conn: &Connection) -> Result<Vec<ProjectId>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT project FROM project_folders UNION SELECT project FROM project_code",
    )?;
    let mut rows = statement.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(project_of(&row.get::<_, Vec<u8>>(0)?)?);
    }
    Ok(out)
}

/// The projects whose download was asked for and isn't done.
pub fn wanted(conn: &Connection) -> Result<Vec<ProjectId>, StoreError> {
    let mut statement = conn.prepare_cached("SELECT project FROM project_code WHERE wanted = 1")?;
    let mut rows = statement.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(project_of(&row.get::<_, Vec<u8>>(0)?)?);
    }
    Ok(out)
}

/// The user here put the project on `device`, or took it away there.
pub fn share(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    device: &str,
    put: bool,
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT INTO project_code_shares (project, device, put) VALUES (?1, ?2, ?3) \
         ON CONFLICT (project, device) DO UPDATE SET put = excluded.put",
        params![project.as_bytes().as_slice(), device, put],
    )?;
    Ok(())
}

/// The same, said on another device: just `now`, or a while ago. Taking
/// away always counts, and only a new word undoes it. Clocks differ, so no
/// time decides which came last.
pub fn heard(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    device: &str,
    put: bool,
    now: bool,
) -> Result<(), StoreError> {
    if !put {
        // What this device still had to say about it is over, too.
        ctx.conn().execute(
            "DELETE FROM project_code_asks \
             WHERE project = ?1 AND about = ?2 AND device != about AND put = 1",
            params![project.as_bytes().as_slice(), device],
        )?;
    } else if !now {
        let taken = ctx
            .conn()
            .prepare_cached(
                "SELECT 1 FROM project_code_shares WHERE project = ?1 AND device = ?2 AND put = 0 \
                 UNION ALL SELECT 1 FROM project_code_barred WHERE device = ?2",
            )?
            .exists(params![project.as_bytes().as_slice(), device])?;
        if taken {
            return Ok(());
        }
    }
    share(ctx, project, device, put)
}

/// `device` may no longer use this one: nor may it get any project's code,
/// whatever was said before.
pub(crate) fn unshare_all(ctx: &mut WriteCtx<'_>, device: &str) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE project_code_shares SET put = 0 WHERE device = ?1",
        [device],
    )?;
    ctx.conn().execute(
        "INSERT OR IGNORE INTO project_code_barred (device) VALUES (?1)",
        [device],
    )?;
    ctx.conn().execute(
        "DELETE FROM project_files_shares WHERE device = ?1",
        [device],
    )?;
    Ok(())
}

/// The user of this device says that the project is to live on `device`,
/// which may then have every file of it from here; `None` takes that back.
pub fn give_files(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    device: Option<&str>,
) -> Result<(), StoreError> {
    match device {
        Some(device) => ctx.conn().execute(
            "INSERT OR REPLACE INTO project_files_shares (project, device) VALUES (?1, ?2)",
            params![project.as_bytes().as_slice(), device],
        )?,
        None => ctx.conn().execute(
            "DELETE FROM project_files_shares WHERE project = ?1",
            [project.as_bytes().as_slice()],
        )?,
    };
    Ok(())
}

/// The device this one's user said the project is to live on.
pub fn files_go_to(conn: &Connection, project: ProjectId) -> Result<Option<String>, StoreError> {
    Ok(conn
        .prepare_cached("SELECT device FROM project_files_shares WHERE project = ?1")?
        .query_row([project.as_bytes().as_slice()], |row| row.get(0))
        .optional()?)
}

/// `device` may use this one again, so what is said about it counts again.
pub(crate) fn allowed_again(ctx: &mut WriteCtx<'_>, device: &str) -> Result<(), StoreError> {
    ctx.conn().execute(
        "DELETE FROM project_code_barred WHERE device = ?1",
        [device],
    )?;
    Ok(())
}

/// This device has a new key: what its old one agreed with others is gone.
pub(crate) fn forget_devices(ctx: &mut WriteCtx<'_>) -> Result<(), StoreError> {
    ctx.conn().execute("DELETE FROM project_code_shares", [])?;
    ctx.conn().execute("DELETE FROM project_files_shares", [])?;
    ctx.conn().execute("DELETE FROM project_code_barred", [])?;
    ctx.conn().execute("DELETE FROM project_code_asks", [])?;
    ctx.conn().execute(
        "DELETE FROM project_code WHERE wanted = 1 AND asked_by IS NOT NULL",
        [],
    )?;
    Ok(())
}

pub fn is_shared(conn: &Connection, project: ProjectId, device: &str) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM project_code_shares WHERE project = ?1 AND device = ?2 AND put = 1",
        )?
        .exists(params![project.as_bytes().as_slice(), device])?)
}

/// Something another device still has to hear about a project's code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub project: ProjectId,
    pub device: String,
    /// The device the project was put on; `device` itself: set it up.
    pub about: String,
    /// Put there, or taken away again.
    pub put: bool,
}

/// Replaces what the device hadn't heard yet: only the last word counts.
/// Returns its number.
pub fn ask(ctx: &mut WriteCtx<'_>, ask: &Ask) -> Result<i64, StoreError> {
    ctx.conn().execute(
        "INSERT OR REPLACE INTO project_code_asks (project, device, about, put) \
         VALUES (?1, ?2, ?3, ?4)",
        params![
            ask.project.as_bytes().as_slice(),
            ask.device,
            ask.about,
            ask.put
        ],
    )?;
    let seq = ctx.conn().last_insert_rowid();
    ctx.changed(Change::Projects);
    Ok(seq)
}

/// What is left to say, in the order it was said, each with its number.
pub fn asks(conn: &Connection) -> Result<Vec<(i64, Ask)>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT project, device, about, put, seq FROM project_code_asks ORDER BY seq",
    )?;
    let mut rows = statement.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let ask = Ask {
            project: project_of(&row.get::<_, Vec<u8>>(0)?)?,
            device: row.get(1)?,
            about: row.get(2)?,
            put: row.get(3)?,
        };
        out.push((row.get(4)?, ask));
    }
    Ok(out)
}

/// Whether it is still to be said: nothing newer replaced or ended it.
pub fn is_pending(conn: &Connection, seq: i64) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM project_code_asks WHERE seq = ?1")?
        .exists([seq])?)
}

/// The device heard it, or never will. A newer word stays.
pub fn answered(ctx: &mut WriteCtx<'_>, seq: i64) -> Result<(), StoreError> {
    ctx.conn()
        .execute("DELETE FROM project_code_asks WHERE seq = ?1", [seq])?;
    Ok(())
}

/// Whether a chat works in the project's folder itself now.
pub fn in_use(conn: &Connection, project: ProjectId) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM chats WHERE project = ?1 AND status IN ('running', 'needs_you') \
             AND id NOT IN (SELECT chat FROM chat_worktrees)",
        )?
        .exists([project.as_bytes().as_slice()])?)
}

/// `chat` gets a worktree of its own once the code is here, or has it.
pub fn want_worktree(ctx: &mut WriteCtx<'_>, chat: ChatId, on: bool) -> Result<(), StoreError> {
    let sql = if on {
        "INSERT OR IGNORE INTO chat_worktrees_wanted (chat) VALUES (?1)"
    } else {
        "DELETE FROM chat_worktrees_wanted WHERE chat = ?1"
    };
    ctx.conn().execute(sql, [chat.as_bytes().as_slice()])?;
    Ok(())
}

pub fn wants_worktree(conn: &Connection, chat: ChatId) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM chat_worktrees_wanted WHERE chat = ?1")?
        .exists([chat.as_bytes().as_slice()])?)
}

/// The project's chats here with a message that hasn't gone out.
pub fn waiting_chats(conn: &Connection, project: ProjectId) -> Result<Vec<ChatId>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT id FROM chats WHERE project = ?1 AND status = 'idle' \
         AND EXISTS (SELECT 1 FROM chat_queue WHERE chat = chats.id)",
    )?;
    let mut rows = statement.query([project.as_bytes().as_slice()])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(
            ChatId::from_slice(&row.get::<_, Vec<u8>>(0)?)
                .ok_or_else(|| StoreError::Corrupt("chat id".into()))?,
        );
    }
    Ok(out)
}
