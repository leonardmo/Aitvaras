//! GitHub and GitLab for agents, through the user's own `gh` or `glab` and git
//! login (#686, #687, #688).
//!
//! Five tools behind the gateway:
//! - `aitvaras_github` reads pull requests, issues and Actions runs.
//! - `aitvaras_git_fetch` brings the remote's branches up to date.
//! - `aitvaras_ask_repository` asks the user for a repository the other two
//!   don't open by themselves.
//!
//! - `aitvaras_github_post` and `aitvaras_git_push` write there (`write.rs`).
//!
//! The first two are reads, so no mode asks about them (D14). What they open is
//! bound instead: the project's own repository, and what the user allowed
//! in the chat. "Own" is never the agent's word. The remote stands in the
//! repository's settings, which an agent may have written, so Aitvaras notes
//! it before the first agent runs in the project ([`note_remote`]) and
//! compares.

mod gh;
mod lab;
mod read;
mod write;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use aitvaras_model::{
    ASK_REPOSITORY_TOOL, ChatId, GIT_FETCH_TOOL, GITHUB_TOOL, ProjectId, RESULT_NOTE, Risk,
    Screening, Tool, ToolDefinition, ToolError, ToolOutput,
};
use aitvaras_policy::Engine;
use aitvaras_store::{Store, StoreError, repositories, restricted};
use aitvaras_tools::network::Commands;
use aitvaras_tools::{AitvarasTool, CallState, LaunchContext};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::git::{self, ForgeKind, Git, Import, RepoAddress};
pub use gh::{Gh, Refused, Repository};
use read::{Ask, Reader};
pub(crate) use write::hides;
pub use write::{WriteCard, write_card};

const NO_REPOSITORY: &str = "`repository` must be owner/name on GitHub, or the whole address \
                             on GitLab, such as gitlab.com/group/name.";

/// How much of an answer one call returns, in bytes: what both CLIs keep.
const PART: usize = 36_000;
/// How long a repository's name counts as checked.
const NAME_CHECKED: Duration = Duration::from_secs(300);

/// Notes the project's remote, once, before an agent runs in `folder`.
pub(crate) async fn note_remote(store: &Store, project: ProjectId, folder: &Path) {
    let noted = store.read(move |conn| repositories::remote(conn, project));
    if project == ProjectId::GENERAL || !matches!(noted, Ok(None)) {
        return;
    }
    let address = git::origin(folder).await.map(|address| address.to_string());
    let note = move |ctx: &mut aitvaras_store::WriteCtx<'_>| {
        repositories::note(ctx, project, address.as_deref().unwrap_or_default())
    };
    // Without a note the user is asked, so nothing is lost.
    let _ = store.write(note).await;
}

/// Whether two addresses lead to the same repository, in ways that are both
/// safe: over HTTPS or SSH, on the same host and port.
fn same(a: &RepoAddress, b: &RepoAddress) -> bool {
    if a == b {
        return true;
    }
    let place = |address: &RepoAddress| match url::Url::parse(address.as_str()) {
        Ok(url) if matches!(url.scheme(), "https" | "ssh") => {
            Some((url.port(), url.path().to_owned()))
        }
        Ok(_) => None,
        Err(_) => Some((None, address.as_str().split_once(':')?.1.to_owned())),
    };
    let tidy = |(port, path): (Option<u16>, String)| {
        let path = path.trim_matches('/');
        (port, path.strip_suffix(".git").unwrap_or(path).to_owned())
    };
    let (Some(one), Some(other)) = (place(a).map(tidy), place(b).map(tidy)) else {
        return false;
    };
    one.0 == other.0
        && match (Repository::at(a), Repository::at(b)) {
            // Both servers ignore the case.
            (Some(a), Some(b)) => a == b,
            _ => a.host().eq_ignore_ascii_case(b.host()) && one.1 == other.1,
        }
}

fn failed(why: impl Into<String>) -> ToolError {
    ToolError::Failed(why.into())
}

fn store_failed(_: StoreError) -> ToolError {
    failed("Aitvaras can't read its own settings right now.")
}

/// What the tools of all launches share.
struct Shared {
    store: Store,
    engine: Arc<Engine>,
    git: Arc<Git>,
    gh: Mutex<Gh>,
    names: Mutex<HashMap<Repository, Instant>>,
    posting: Arc<tokio::sync::Mutex<()>>,
}

/// The tools, for [`aitvaras_tools::Gateway::add_tool`].
#[derive(Clone)]
pub struct GitHubTools(Arc<Shared>);

impl std::fmt::Debug for GitHubTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GitHubTools")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Read,
    Fetch,
    Ask,
    Post,
    Push,
}

#[derive(Debug)]
struct Offer {
    tools: GitHubTools,
    kind: Kind,
}

impl GitHubTools {
    pub fn new(store: Store, engine: Arc<Engine>, git: Arc<Git>) -> Self {
        GitHubTools(Arc::new(Shared {
            store,
            engine,
            git,
            gh: Mutex::default(),
            names: Mutex::default(),
            posting: Default::default(),
        }))
    }

    /// Another `gh`, for tests.
    pub fn with_gh(self, gh: Gh) -> Self {
        *self.0.gh.lock().unwrap_or_else(PoisonError::into_inner) = gh;
        self
    }

    pub fn all(&self) -> Vec<Arc<dyn AitvarasTool>> {
        [Kind::Read, Kind::Fetch, Kind::Ask, Kind::Post, Kind::Push]
            .into_iter()
            .map(|kind| {
                let tools = self.clone();
                Arc::new(Offer { tools, kind }) as Arc<dyn AitvarasTool>
            })
            .collect()
    }
}

impl AitvarasTool for Offer {
    fn for_launch(&self, launch: &LaunchContext) -> Option<Arc<dyn Tool>> {
        let chat = launch.chat?;
        let project = launch.project.filter(|p| *p != ProjectId::GENERAL)?;
        // Not for one that only reads its project (Lockdown, background jobs).
        let commands = launch.writing()?;
        let shared = self.tools.0.clone();
        // A search names what the chat is about, like one on the web.
        let mark = shared
            .store
            .read(|conn| restricted::mark(conn, chat))
            .ok()?;
        if !restricted::may_browse(mark) {
            return None;
        }
        let call = Call {
            shared,
            chat,
            project,
            folder: launch.cwd.clone(),
            state: launch.state.clone(),
            commands,
        };
        Some(match self.kind {
            Kind::Read => Arc::new(ReadTool(call, read_definition())),
            Kind::Fetch => Arc::new(FetchTool(call, fetch_definition())),
            Kind::Ask => Arc::new(AskTool(call, ask_definition())),
            Kind::Post => Arc::new(write::WriteTool(Arc::new(call), write::post_definition())),
            Kind::Push => Arc::new(write::WriteTool(Arc::new(call), write::push_definition())),
        })
    }
}

/// One launch's view.
struct Call {
    shared: Arc<Shared>,
    chat: ChatId,
    project: ProjectId,
    folder: PathBuf,
    state: watch::Receiver<CallState>,
    commands: Commands,
}

impl std::fmt::Debug for Call {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Call")
            .field("chat", &self.chat)
            .finish_non_exhaustive()
    }
}

impl Call {
    fn gh(&self) -> Gh {
        let gh = self
            .shared
            .gh
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        gh.clone()
    }

    fn import(&self) -> Import {
        Import {
            sandbox: self.commands.sandbox.clone(),
            env: self.commands.env.clone(),
        }
    }

    fn full_access(&self) -> bool {
        let mode = self.state.borrow().mode;
        self.shared.engine.in_full_access(self.chat, mode)
    }

    /// The project's own remote: the one in the repository's settings, if it
    /// is the one Aitvaras knows. The error is for the agent.
    async fn own_remote(&self) -> Result<RepoAddress, ToolError> {
        let now = git::origin(&self.folder).await.ok_or_else(|| {
            failed("The project's repository has no remote called origin that Aitvaras can use.")
        })?;
        let project = self.project;
        let known = self
            .shared
            .store
            .read(move |conn| repositories::remote(conn, project))
            .map_err(store_failed)?
            .and_then(|known| RepoAddress::parse(&known));
        if known.is_some_and(|known| same(&known, &now)) || self.full_access() {
            return Ok(now);
        }
        Err(failed(format!(
            "The project's remote is {now} now, which the user hasn't confirmed. If the task \
             needs it, ask them with {ASK_REPOSITORY_TOOL} and this address as `remote`."
        )))
    }

    /// Where a call reads, for words about it.
    fn forge(&self, named: &Value) -> ForgeKind {
        let named = named.as_str().and_then(Repository::parse);
        let found = named.or_else(|| {
            let project = self.project;
            let store = &self.shared.store;
            let known = store.read(move |conn| repositories::remote(conn, project));
            Repository::at(&RepoAddress::parse(&known.ok()??)?)
        });
        found.map_or(ForgeKind::GitHub, |repository| repository.forge())
    }

    /// The repository to read: `named` if the user allowed it, or the own one.
    async fn repository(&self, named: &Value) -> Result<Repository, ToolError> {
        let own = self.own_remote().await;
        if named.is_null() {
            return Repository::at(&own?).ok_or_else(|| {
                failed(
                    "Aitvaras can't tell from the remote's address that the project is on GitHub \
                     or GitLab, the only places it reads so far. If it is there, give `repository`.",
                )
            });
        }
        let named = named
            .as_str()
            .and_then(Repository::parse)
            .ok_or_else(|| ToolError::InvalidInput(NO_REPOSITORY.into()))?;
        if own.is_ok_and(|own| Repository::at(&own).as_ref() == Some(&named)) || self.full_access()
        {
            return Ok(named);
        }
        let (chat, name) = (self.chat, named.to_string());
        let allowed = self
            .shared
            .store
            .read(move |conn| repositories::is_allowed(conn, chat, &name))
            .map_err(store_failed)?;
        if allowed {
            return Ok(named);
        }
        Err(failed(format!(
            "The user hasn't allowed {named} in this chat. If the task needs it, ask them with \
             {ASK_REPOSITORY_TOOL}."
        )))
    }

    async fn read(&self, input: &Value) -> Result<String, ToolError> {
        let ask = Ask::parse(input).map_err(ToolError::InvalidInput)?;
        let start = match &input["start"] {
            Value::Null => None,
            start => Some(
                start
                    .as_u64()
                    .and_then(|start| usize::try_from(start).ok())
                    .ok_or_else(|| ToolError::InvalidInput("`start` must be a number.".into()))?,
            ),
        };
        let repository = self.repository(&input["repository"]).await?;
        let gh = self.gh();
        let reader = Reader {
            gh: &gh,
            folder: &self.folder,
            repository: &repository,
        };
        let refused = |refused: Refused| failed(refused.words(repository.forge()));
        self.check_name(&reader).await?;
        let text = reader.read(&ask).await.map_err(refused)?;
        Ok(answer(
            &repository,
            &clean(&text),
            start,
            ask.starts_at_end(),
        ))
    }

    /// An old name leads on to the repository's new one, which may be
    /// anybody's.
    async fn check_name(&self, reader: &Reader<'_>) -> Result<(), ToolError> {
        let checked = {
            let names = self.shared.names.lock();
            let names = names.unwrap_or_else(PoisonError::into_inner);
            names.get(reader.repository).copied()
        };
        if checked.is_some_and(|at| at.elapsed() < NAME_CHECKED) {
            return Ok(());
        }
        self.check_name_now(reader).await
    }

    async fn check_name_now(&self, reader: &Reader<'_>) -> Result<(), ToolError> {
        let now = reader
            .name_now()
            .await
            .map_err(|error| failed(error.words(reader.repository.forge())))?;
        if !now.eq_ignore_ascii_case(&reader.repository.full_name()) {
            let title = reader.repository.forge().title();
            return Err(failed(match reader.repository.beside(&now) {
                Some(now) => format!(
                    "{} is now {now}. Ask the user to change the project's remote, or ask for \
                     the new name with {ASK_REPOSITORY_TOOL}.",
                    reader.repository
                ),
                None => format!("{title}'s answer can't be read."),
            }));
        }
        let mut names = self
            .shared
            .names
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        names.insert(reader.repository.clone(), Instant::now());
        Ok(())
    }

    /// What the activity log says of a fetch: the project's noted remote,
    /// the only one it fetches from outside Full access. There the result
    /// names the address.
    fn describe_fetch(&self) -> String {
        let project = self.project;
        let known = self
            .shared
            .store
            .read(move |conn| repositories::remote(conn, project));
        match known.ok().flatten().filter(|known| !known.is_empty()) {
            Some(known) if !self.full_access() => format!("Fetch from {known}"),
            _ => "Fetch from the project's remote".into(),
        }
    }

    async fn fetch(&self) -> Result<ToolOutput, ToolError> {
        let address = self.own_remote().await?;
        let fetched = git::fetch(&self.shared.git, &self.folder, &address, self.import())
            .await
            .map_err(|error| {
                failed(redact(&format!(
                    "Nothing was fetched from {address}: {error}."
                )))
            })?;
        let moved = fetched.moved;
        let left_out = match fetched.left_out {
            0 => String::new(),
            1 => "\n1 branch was left out, whose name isn't valid text.".into(),
            n => format!("\n{n} branches were left out, whose names aren't valid text."),
        };
        if moved.is_empty() {
            return Ok(ToolOutput {
                summary: format!("The remote's branches were up to date.{left_out}"),
                detail: Some(format!("From {address}: nothing new.")),
            });
        }
        let short = |id: &str| id.get(..12).unwrap_or(id).to_owned();
        let mut out = format!("{RESULT_NOTE}\n\nThese branches of origin moved:");
        for branch in moved.iter().take(200) {
            let from = branch.from.as_deref().map_or("new".to_owned(), short);
            let to = branch.to.as_deref().map_or("deleted".to_owned(), short);
            out.push_str(&format!("\norigin/{}: {from} -> {to}", branch.branch));
        }
        if moved.len() > 200 {
            out.push_str(&format!("\nand {} more", moved.len() - 200));
        }
        out.push_str(&left_out);
        Ok(ToolOutput {
            summary: clean(&out),
            // For the log, so only what isn't the remote's own words: a
            // branch can have any name.
            detail: Some(format!("From {address}: branches moved: {}.", moved.len())),
        })
    }

    /// The user said yes to `asked` on a card, or Full access did.
    async fn allow(&self, asked: Asked) -> Result<&'static str, ToolError> {
        // Nobody read a card, so nothing stays allowed after it.
        if self.full_access() {
            return Ok("Allowed while the chat has Full access.");
        }
        let (chat, project) = (self.chat, self.project);
        let store = &self.shared.store;
        match asked {
            Asked::Repository(repository) => {
                let name = repository.to_string();
                store
                    .write(move |ctx| repositories::allow(ctx, chat, &name))
                    .await
                    .map_err(store_failed)?;
                Ok("Allowed in this chat.")
            }
            Asked::Remote(address) => {
                // The card named this address. Only if the remote is still
                // the same one is it the project's.
                let now = git::origin(&self.folder).await;
                if !now.is_some_and(|now| same(&address, &now)) {
                    return Err(failed("This isn't the address of the project's remote."));
                }
                let address = address.to_string();
                store
                    .write(move |ctx| repositories::confirm(ctx, project, &address))
                    .await
                    .map_err(store_failed)?;
                Ok("Confirmed as the project's remote.")
            }
        }
    }
}

/// What an agent asks the user for. Two things, since the yes to the second
/// reaches further: every chat of the project, from then on.
enum Asked {
    Repository(Repository),
    Remote(RepoAddress),
}

impl Asked {
    fn parse(input: &Value) -> Result<Self, String> {
        match (&input["repository"], &input["remote"]) {
            (Value::String(text), Value::Null) => Repository::parse(text)
                .map(Asked::Repository)
                .ok_or_else(|| NO_REPOSITORY.into()),
            (Value::Null, Value::String(text)) => RepoAddress::parse(text)
                .map(Asked::Remote)
                .ok_or_else(|| "`remote` must be the address of the project's remote.".into()),
            _ => Err("Give either `repository` or `remote`.".into()),
        }
    }

    /// What the card says: all the yes allows.
    fn describe(&self) -> String {
        match self {
            Asked::Repository(repository) => {
                let title = repository.forge().title();
                format!("Read {repository} with your {title} login in this chat")
            }
            Asked::Remote(address) => format!(
                "Use {address} as this project's remote from now on: every chat in the project \
                 may read it and fetch from it with your login, without asking"
            ),
        }
    }
}

/// The note that this is data (D19), then the part that was asked for.
fn answer(repository: &Repository, text: &str, start: Option<usize>, from_end: bool) -> String {
    let length = text.len();
    let start = start.unwrap_or(if from_end {
        length.saturating_sub(PART)
    } else {
        0
    });
    let start = text.floor_char_boundary(start);
    let end = text.floor_char_boundary(start.saturating_add(PART));
    let mut out = format!("{RESULT_NOTE}\nFrom {repository}:\n\n");
    if start > 0 && start < length {
        out.push_str(&format!(
            "[Starts at {start} of {length}. Call again with a smaller \"start\" for what is before.]\n\n"
        ));
    }
    match &text[start..end] {
        "" => out.push_str("[Nothing here.]"),
        part => out.push_str(part),
    }
    if end < length {
        out.push_str(&format!(
            "\n\n[Part {start} to {end} of {length}. For more, call again with \"start\": {end}.]"
        ));
    }
    out
}

/// No colours or other control characters, which could hide text, and no
/// tokens.
pub(crate) fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.next_if_eq(&'[').is_some() {
            // Digits and signs up to the letter that says what it does.
            while chars.next_if(|c| matches!(c, ' '..='?')).is_some() {}
            chars.next_if(|c| matches!(c, '@'..='~'));
        } else if !c.is_control() || matches!(c, '\n' | '\t') {
            out.push(c);
        }
    }
    redact(&out)
}

/// `text` without tokens of GitHub or GitLab: somebody may have pasted one, or a
/// program printed it. GitHub's start with `gh`, a letter for the kind and `_`,
/// or with `github_`, and have a long part without `_`, which names in code
/// don't. GitLab's start with `gl`, letters for the kind and `-`, and go on with
/// a long text that switches between small letters, capitals and digits far more
/// often than words do, or with 40 letters and digits.
fn redact(text: &str) -> String {
    const REMOVED: &str = "[token removed]";
    let in_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let has_run = |rest: &str| rest.split('_').any(|part| part.len() >= 20);
    let is_token = |word: &str| {
        let short = word.strip_prefix("gh").and_then(|rest| {
            let rest = rest.strip_prefix(['p', 'o', 'u', 's', 'r'])?;
            rest.strip_prefix('_')
        });
        short.is_some_and(has_run) || word.strip_prefix("github_").is_some_and(has_run)
    };
    let is_lab_token = |word: &str, tail: &str| {
        let kind = word.strip_prefix("gl").unwrap_or_default();
        let kind_ok = (2..=8).contains(&kind.len()) && kind.bytes().all(|b| b.is_ascii_lowercase());
        let Some(after) = tail[word.len()..].strip_prefix('-').filter(|_| kind_ok) else {
            return false;
        };
        let end = after.find(|c| !in_word(c) && c != '-');
        let run = &after[..end.unwrap_or(after.len())];
        let solid = run.split(['-', '_']).any(|part| part.len() >= 40);
        let kinds: Vec<_> = (run.bytes())
            .filter(u8::is_ascii_alphanumeric)
            .map(|b| (b.is_ascii_uppercase(), b.is_ascii_digit()))
            .collect();
        let switches = kinds.windows(2).filter(|two| two[0] != two[1]).count();
        let capitals = kinds.contains(&(true, false));
        run.len() >= 20 && (solid || capitals && 4 * switches >= kinds.len())
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(in_word) {
        let tail = &rest[at..];
        let word = &tail[..tail.find(|c| !in_word(c)).unwrap_or(tail.len())];
        out.push_str(&rest[..at]);
        // Also behind something else, as in `x_gho_…`.
        let mut starts = word.match_indices('g').map(|(at, _)| at);
        let found = starts.find(|start| {
            is_token(&word[*start..]) || is_lab_token(&word[*start..], &tail[*start..])
        });
        match found {
            Some(start) => {
                out.push_str(&word[..start]);
                out.push_str(REMOVED);
            }
            None => out.push_str(word),
        }
        rest = &tail[word.len()..];
        if out.ends_with(REMOVED) {
            // Some kinds go on after a dot or a dash.
            rest = rest.trim_start_matches(|c| in_word(c) || matches!(c, '.' | '-'));
        }
    }
    out.push_str(rest);
    out
}

fn definition(
    name: &str,
    title: &str,
    description: &str,
    risk: Risk,
    input: Value,
) -> ToolDefinition {
    ToolDefinition {
        name: name.into(),
        title: title.into(),
        description: description.into(),
        risk,
        input_schema: input,
        annotations: None,
        always_asks: false,
    }
}

fn read_definition() -> ToolDefinition {
    definition(
        GITHUB_TOOL,
        "Read GitHub or GitLab",
        "Reads the project's repository on GitHub or GitLab with the user's login: pull requests \
         (merge requests on GitLab; with description, reviews and comments), their changes and \
         checks, issues with comments, Actions runs or pipelines and their logs. Use it instead \
         of the gh and glab commands, which aren't signed in inside the sandbox. It only reads.",
        Risk::Read,
        json!({
            "type": "object",
            "properties": {
                "what": {
                    "type": "string",
                    "enum": read::WHAT,
                    "description": "pull_requests, issues and runs are lists. pull_request, diff, \
                                    checks and issue take that number, run a run's, log a job's \
                                    (checks and run name the jobs). search looks for `text` in \
                                    issues and pull requests."
                },
                "number": { "type": "integer", "minimum": 1 },
                "state": { "type": "string", "enum": ["open", "closed", "all"] },
                "text": { "type": "string", "description": "Plain words to search for" },
                "page": { "type": "integer", "minimum": 1, "description": "Of a list" },
                "start": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "For a long answer: where to continue, as the last one said"
                },
                "repository": {
                    "type": "string",
                    "description": "Another repository, which the user must allow first: \
                                    owner/name on GitHub, or the whole address on GitLab \
                                    (gitlab.com/group/name). Leave it out for the project's own."
                }
            },
            "required": ["what"]
        }),
    )
}

fn fetch_definition() -> ToolDefinition {
    definition(
        GIT_FETCH_TOOL,
        "Fetch from the remote",
        "Fetches the branches of the project's remote with the user's login, like `git fetch \
         origin`. It updates origin/… only: no branch of the project, no file, no tag.",
        Risk::Read,
        json!({ "type": "object", "properties": {} }),
    )
}

fn ask_definition() -> ToolDefinition {
    definition(
        ASK_REPOSITORY_TOOL,
        "Read a repository",
        "Asks the user to let this chat read another repository on GitHub or GitLab with their \
         login, or to confirm the project's remote after it changed. Only when the task needs it.",
        Risk::Confirmable,
        json!({
            "type": "object",
            "properties": {
                "repository": {
                    "type": "string",
                    "description": "To read in this chat: owner/name on GitHub, or the whole \
                                    address on GitLab (gitlab.com/group/name)"
                },
                "remote": {
                    "type": "string",
                    "description": "Instead: the address of the project's remote, to confirm it \
                                    after it changed"
                }
            }
        }),
    )
}

#[derive(Debug)]
struct ReadTool(Call, ToolDefinition);

#[async_trait]
impl Tool for ReadTool {
    fn definition(&self) -> &ToolDefinition {
        &self.1
    }

    fn describe(&self, input: &Value) -> String {
        Ask::parse(input).map_or_else(
            |_| self.1.title.clone(),
            |ask| ask.describe(self.0.forge(&input["repository"])),
        )
    }

    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        let summary = self.0.read(&input).await?;
        Ok(ToolOutput {
            summary,
            detail: None,
        })
    }
}

#[derive(Debug)]
struct FetchTool(Call, ToolDefinition);

#[async_trait]
impl Tool for FetchTool {
    fn definition(&self) -> &ToolDefinition {
        &self.1
    }

    fn describe(&self, _input: &Value) -> String {
        self.0.describe_fetch()
    }

    /// It runs like a read and still changes the user's repository.
    fn is_logged(&self) -> bool {
        true
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        self.0.fetch().await
    }
}

#[derive(Debug)]
struct AskTool(Call, ToolDefinition);

#[async_trait]
impl Tool for AskTool {
    fn definition(&self) -> &ToolDefinition {
        &self.1
    }

    fn describe(&self, input: &Value) -> String {
        Asked::parse(input).map_or_else(|_| self.1.title.clone(), |asked| asked.describe())
    }

    fn screen(&self, input: &Value) -> Screening {
        match Asked::parse(input) {
            Ok(_) => Screening::Usual,
            Err(why) => Screening::Refused(why),
        }
    }

    /// The answer is for the one thing the card names.
    fn remembers(&self) -> bool {
        false
    }

    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        let asked = Asked::parse(&input).map_err(ToolError::InvalidInput)?;
        let summary = self.0.allow(asked).await?.to_owned();
        Ok(ToolOutput {
            summary,
            detail: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "github.com";

    fn address(text: &str) -> RepoAddress {
        RepoAddress::parse(text).unwrap()
    }

    #[test]
    fn a_gitlab_token_goes_nowhere() {
        let long = "aB3dE6gH9jK2mN5pQ8rS";
        let hex = "0123456789abcdef01234567".repeat(2)[..40].to_owned();
        for (kind, rest) in [
            ("glpat", long.to_owned()),
            ("glpat", format!("{long}.01.a1b2c3d4e")),
            ("glrt", format!("t1_{long}")),
            ("gldt", format!("-{}", &long[..19])),
            ("glptt", hex),
        ] {
            let token = format!("{kind}-{rest}");
            let text = redact(&format!("x={token}, https://oauth2:{token}@gitlab.com/a"));
            assert_eq!(
                text,
                "x=[token removed], https://oauth2:[token removed]@gitlab.com/a"
            );
        }
        let hash = "0123456789abcdef".repeat(2);
        for fine in [
            "glass-and-some-other-long-words glue-2-with-a-long-name glpat-short",
            "docs/global-settings-for-the-API-and-CLI.md",
            "singleton-Pattern-in-the-Core-Crate",
            &format!("global-{hash}.css"),
        ] {
            assert_eq!(redact(fine), fine);
        }
    }

    #[test]
    fn a_remote_is_the_same_only_where_it_leads_to_the_same_place() {
        let known = "https://github.com/alex/site.git";
        let (scp, port) = (
            format!("git@{HOST}:Alex/Site"),
            format!("ssh://git@{HOST}:2222/alex/site.git"),
        );
        for (known, now, is) in [
            (known, scp.as_str(), true),
            (known, "https://github.com/alex/site", true),
            (known, "https://github.com/alex/other", false),
            (known, "https://github.example.com/alex/site", false),
            // Anyone on the way could change what arrives.
            (known, "http://github.com/alex/site.git", false),
            (known, "git://github.com/alex/site.git", false),
            (known, port.as_str(), false),
            (
                "https://git.example.org/a/b",
                "git@git.example.org:a/b.git",
                true,
            ),
            (
                "https://git.example.org/a/b",
                "https://git.example.org/A/b",
                false,
            ),
            (
                "https://git.example.org/a/b",
                "https://git.example.org:8443/a/b",
                false,
            ),
            (
                "https://git.example.org/a/b",
                "http://git.example.org/a/b",
                false,
            ),
            (
                "http://git.example.org/a/b",
                "http://git.example.org/a/b",
                true,
            ),
        ] {
            assert_eq!(same(&address(known), &address(now)), is, "{known} {now}");
        }
    }

    #[test]
    fn tokens_and_control_characters_go() {
        let long = "aB3".repeat(15);
        for kind in ['p', 'o', 'u', 's', 'r'] {
            let text = clean(&format!(
                "a x_gh{kind}_{long} b\u{1b}[8;1m \u{0}ä\u{1b} gh{kind}_x"
            ));
            assert_eq!(text, format!("a x_[token removed] b ä gh{kind}_x"));
        }
        assert_eq!(clean(&format!("=github_{long};")), "=[token removed];");
        let more = format!("ghs_12_{long}.{long}-x {long}");
        assert_eq!(clean(&more), format!("[token removed] {long}"));
        let fine = "github_actions_workflow_configuration right_click_context_menu laughs_at_it";
        assert_eq!(clean(fine), fine);
    }

    #[test]
    fn a_long_answer_comes_in_parts() {
        let repository = Repository::parse("alex/site").unwrap();
        let text = "ä1".repeat(PART);
        let first = answer(&repository, &text, None, false);
        assert!(first.starts_with(RESULT_NOTE));
        assert!(first.ends_with("call again with \"start\": 36000.]"));
        assert!(first.len() < 38_000);
        let last = answer(&repository, &text, None, true);
        assert!(last.contains(&format!("of {}. Call again with a smaller", text.len())));
        assert!(last.ends_with("ä1"));
        assert!(answer(&repository, &text, Some(usize::MAX), false).contains("Nothing here"));
        assert!(answer(&repository, &text, Some(1), false).contains("ä1"));
    }
}
