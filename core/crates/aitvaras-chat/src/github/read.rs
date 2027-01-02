//! What an agent can read of a repository on GitHub, as text (#686). On GitLab
//! the same questions go to `lab.rs`.

use std::fmt::Write as _;
use std::path::Path;

use serde_json::Value;

use super::gh::{Gh, Refused, Repository};
use crate::git::ForgeKind;

const JSON: &str = "application/vnd.github+json";
const DIFF: &str = "application/vnd.github.diff";
/// Entries of a list on one page.
pub(super) const PER_PAGE: &str = "30";
/// Pages of 100 comments, reviews, jobs or checks read at most.
pub(super) const MAX_PAGES: usize = 5;
const MAX_SEARCH: usize = 200;

/// One request, checked: numbers are numbers, and words come from here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    PullRequests { state: &'static str, page: u64 },
    PullRequest(u64),
    Diff(u64),
    Checks(u64),
    Issues { state: &'static str, page: u64 },
    Issue(u64),
    Search { words: String, page: u64 },
    Runs { page: u64 },
    Run(u64),
    Log(u64),
}

pub const WHAT: &[&str] = &[
    "pull_requests",
    "pull_request",
    "diff",
    "checks",
    "issues",
    "issue",
    "search",
    "runs",
    "run",
    "log",
];

impl Ask {
    pub fn parse(input: &Value) -> Result<Self, String> {
        let whole = |key: &str| match &input[key] {
            Value::Null => Ok(None),
            value => match value.as_u64().filter(|n| *n > 0) {
                Some(number) => Ok(Some(number)),
                None => Err(format!("`{key}` must be a whole number above 0.")),
            },
        };
        let page = whole("page")?.unwrap_or(1);
        let number = whole("number")?;
        let number = || number.ok_or("`number` is missing.".to_owned());
        let state = match input["state"].as_str() {
            None if input["state"].is_null() => "open",
            Some("open") => "open",
            Some("closed") => "closed",
            Some("all") => "all",
            _ => return Err("`state` is open, closed or all.".into()),
        };
        Ok(match input["what"].as_str().unwrap_or_default() {
            "pull_requests" => Ask::PullRequests { state, page },
            "pull_request" => Ask::PullRequest(number()?),
            "diff" => Ask::Diff(number()?),
            "checks" => Ask::Checks(number()?),
            "issues" => Ask::Issues { state, page },
            "issue" => Ask::Issue(number()?),
            "search" => Ask::Search {
                words: search_words(input["text"].as_str().unwrap_or_default())?,
                page,
            },
            "runs" => Ask::Runs { page },
            "run" => Ask::Run(number()?),
            "log" => Ask::Log(number()?),
            _ => return Err(format!("`what` is one of: {}.", WHAT.join(", "))),
        })
    }

    /// For the activity log, without the agent's own words.
    pub fn describe(&self, forge: ForgeKind) -> String {
        let request = forge.request();
        let (runs, run, job) = match forge {
            ForgeKind::GitHub => ("Actions runs", "Actions run", "Actions job"),
            ForgeKind::GitLab => ("pipelines", "pipeline", "CI job"),
        };
        let what = match self {
            Ask::PullRequests { .. } => format!("Read the {request}s"),
            Ask::PullRequest(n) => format!("Read {request} {n}"),
            Ask::Diff(n) => format!("Read the changes of {request} {n}"),
            Ask::Checks(n) => format!("Read the checks of {request} {n}"),
            Ask::Issues { .. } => "Read the issues".into(),
            Ask::Issue(n) => format!("Read issue {n}"),
            Ask::Search { .. } => format!("Search the issues and {request}s"),
            Ask::Runs { .. } => format!("Read the {runs}"),
            Ask::Run(n) => format!("Read {run} {n}"),
            Ask::Log(n) => format!("Read the log of {job} {n}"),
        };
        format!("{what} on {}", forge.title())
    }

    /// What matters in a log is at its end.
    pub fn starts_at_end(&self) -> bool {
        matches!(self, Ask::Log(_))
    }
}

/// Each word in quotes, so that none is a qualifier: `repo:other/one` would
/// search there, too.
fn search_words(text: &str) -> Result<String, String> {
    let words: Vec<String> = text
        .split(|c: char| c.is_whitespace() || c.is_control() || c == '"' || c == '\\')
        .filter(|word| !word.is_empty())
        .map(|word| format!("\"{word}\""))
        .collect();
    if words.is_empty() || text.len() > MAX_SEARCH {
        return Err(format!(
            "`text` must be 1 to {MAX_SEARCH} characters to search for."
        ));
    }
    Ok(words.join(" "))
}

pub(super) fn unreadable() -> Refused {
    Refused::Other("The answer can't be read.".into())
}

/// A branch's name as one part of a path.
pub(super) fn path_part(name: &str) -> String {
    name.bytes()
        .map(|b| match b {
            b if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') => char::from(b).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// The user's `gh` for one repository.
pub struct Reader<'a> {
    pub gh: &'a Gh,
    pub folder: &'a Path,
    pub repository: &'a Repository,
}

/// A post to look for.
#[derive(Clone, Copy, Debug)]
pub struct Sought<'a> {
    pub number: u64,
    /// It is on a pull request, not on an issue.
    pub on_request: bool,
    /// The commit a review is of; `None` for a comment.
    pub commit: Option<&'a str>,
    pub text: &'a str,
    /// A review's line comments: path and text.
    pub lines: &'a [(&'a str, &'a str)],
    /// It isn't older than this.
    pub not_before: &'a str,
}

impl Reader<'_> {
    fn on_gitlab(&self) -> bool {
        self.repository.forge() == ForgeKind::GitLab
    }

    fn accept(&self) -> &'static str {
        if self.on_gitlab() {
            "application/json"
        } else {
            JSON
        }
    }

    pub(super) async fn json(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, Refused> {
        let bytes = self
            .gh
            .get(self.folder, self.repository, path, query, self.accept())
            .await?;
        serde_json::from_slice(&bytes).map_err(|_| unreadable())
    }

    pub(super) async fn text(&self, path: &str, accept: &str) -> Result<String, Refused> {
        let bytes = self
            .gh
            .get(self.folder, self.repository, path, &[], accept)
            .await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// All entries, up to [`MAX_PAGES`] pages; `key` names the list in an
    /// answer that isn't one itself. True when there are more.
    pub(super) async fn all(&self, path: &str, key: &str) -> Result<(Vec<Value>, bool), Refused> {
        let mut entries = Vec::new();
        for page in 1..=MAX_PAGES {
            let page = page.to_string();
            let answer = self
                .json(path, &[("per_page", "100"), ("page", &page)])
                .await?;
            let list = if key.is_empty() {
                &answer
            } else {
                &answer[key]
            };
            let list = list.as_array().cloned().unwrap_or_default();
            let last = list.len() < 100;
            entries.extend(list);
            if last {
                return Ok((entries, false));
            }
        }
        Ok((entries, true))
    }

    /// The name it has there now. An old name leads to the repository
    /// that was renamed or handed on, which nobody allowed.
    pub async fn name_now(&self) -> Result<String, Refused> {
        let answer = self.json(&self.repository.path(""), &[]).await?;
        let key = if self.on_gitlab() {
            "path_with_namespace"
        } else {
            "full_name"
        };
        Ok(str_of(&answer[key]).to_owned())
    }

    /// Whether an answer is about this repository, by the address in it. An
    /// issue that was transferred leads to its new place, which may be a
    /// private one nobody allowed.
    fn is_in_it(&self, address: &Value) -> Result<(), Refused> {
        let own = format!("/{}", self.repository.path(""));
        if str_of(address).to_ascii_lowercase().ends_with(&own) {
            Ok(())
        } else {
            Err(Refused::Other(
                "This is in another repository now, which GitHub leads to from here.".into(),
            ))
        }
    }

    /// The commit of pull request `n`, or `None` if it is an issue.
    /// `on_request` is which of the two the agent says it is.
    pub async fn commit_of(
        &self,
        n: u64,
        on_request: Option<bool>,
    ) -> Result<Option<String>, Refused> {
        if self.on_gitlab() {
            return self.lab_commit_of(n, on_request).await;
        }
        let issue = self
            .json(&self.repository.path(&format!("issues/{n}")), &[])
            .await?;
        self.is_in_it(&issue["repository_url"])?;
        let is_issue = issue["pull_request"].is_null();
        if on_request == Some(is_issue) {
            let is = if is_issue {
                "an issue"
            } else {
                "a pull request"
            };
            return Err(Refused::Other(format!("{n} is {is}.")));
        }
        if is_issue {
            return Ok(None);
        }
        let pull = self
            .json(&self.repository.path(&format!("pulls/{n}")), &[])
            .await?;
        self.is_in_it(&pull["base"]["repo"]["url"])?;
        match str_of(&pull["head"]["sha"]) {
            "" => Err(unreadable()),
            commit => Ok(Some(commit.to_owned())),
        }
    }

    /// The page of the user's own post like this one. An error when it can't
    /// be told.
    pub async fn find_post(&self, sought: &Sought<'_>) -> Result<Option<String>, Refused> {
        if self.on_gitlab() {
            return self.lab_find_post(sought).await;
        }
        let Sought {
            number: n,
            commit,
            text,
            lines,
            not_before,
            ..
        } = *sought;
        let user = self.json("user", &[]).await?;
        let user = str_of(&user["login"]);
        if user.is_empty() {
            return Err(unreadable());
        }
        let entries = if commit.is_some() {
            let path = self.repository.path(&format!("pulls/{n}/reviews"));
            let (reviews, more) = self.all(&path, "").await?;
            if more {
                return Err(unreadable());
            }
            reviews
        } else {
            // The newest are on the last page.
            let issue = self.repository.path(&format!("issues/{n}"));
            let count = self.json(&issue, &[]).await?["comments"].as_u64();
            let last = count.ok_or_else(unreadable)? / 100 + 1;
            let mut found = Vec::new();
            for page in last.saturating_sub(1).max(1)..=last + 1 {
                let page = page.to_string();
                let query = [("per_page", "100"), ("page", page.as_str())];
                let list = self.json(&format!("{issue}/comments"), &query).await?;
                found.extend(list.as_array().cloned().ok_or_else(unreadable)?);
            }
            found
        };
        let body = |entry: &Value| {
            let body = str_of(&entry["body"]).replace("\r\n", "\n");
            body.trim().to_owned()
        };
        for entry in entries.iter().rev() {
            let same = body(entry) == text
                && str_of(&entry["user"]["login"]).eq_ignore_ascii_case(user)
                && commit.is_none_or(|commit| entry["commit_id"] == commit)
                // Both in the one format GitHub has, so they sort as text.
                && ["created_at", "submitted_at"]
                    .iter()
                    .filter_map(|at| entry[at].as_str())
                    .all(|at| at >= not_before);
            if !same {
                continue;
            }
            if commit.is_some() {
                let id = entry["id"].as_u64().ok_or_else(unreadable)?;
                let path = format!("pulls/{n}/reviews/{id}/comments");
                let (there, more) = self.all(&self.repository.path(&path), "").await?;
                let mut there: Vec<(String, String)> = (there.iter())
                    .map(|one| (str_of(&one["path"]).to_owned(), body(one)))
                    .collect();
                let mut wanted: Vec<(String, String)> = (lines.iter())
                    .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
                    .collect();
                there.sort();
                wanted.sort();
                if more || there != wanted {
                    continue;
                }
            }
            return Ok(Some(line(&entry["html_url"])));
        }
        Ok(None)
    }

    pub async fn default_branch(&self) -> Result<String, Refused> {
        let answer = self.json(&self.repository.path(""), &[]).await?;
        match str_of(&answer["default_branch"]) {
            "" => Err(unreadable()),
            name => Ok(name.to_owned()),
        }
    }

    /// Whether the server keeps `branch` from being changed directly, by branch
    /// protection or a rule. One that isn't there yet can have rules, too;
    /// without any it is `None`. The caller made sure that the login sees the
    /// repository: otherwise GitHub says of everything that it isn't there.
    pub async fn is_protected(&self, branch: &str) -> Result<Option<bool>, Refused> {
        if self.on_gitlab() {
            return self.lab_is_protected(branch).await;
        }
        let name = path_part(branch);
        let there = match self
            .json(&self.repository.path(&format!("branches/{name}")), &[])
            .await
        {
            Ok(answer) => match answer["protected"].as_bool() {
                Some(true) => return Ok(Some(true)),
                Some(false) => Some(false),
                None => return Err(unreadable()),
            },
            Err(Refused::NotFound) => None,
            Err(refused) => return Err(refused),
        };
        let rules = self.repository.path(&format!("rules/branches/{name}"));
        match self.json(&rules, &[("per_page", "100")]).await {
            Ok(rules) => {
                let rules = rules.as_array().ok_or_else(unreadable)?;
                let ruled = rules.iter().any(|rule| {
                    matches!(
                        str_of(&rule["type"]),
                        "update" | "pull_request" | "merge_queue"
                    )
                });
                Ok(if ruled { Some(true) } else { there })
            }
            // Older servers have no rules.
            Err(Refused::NotFound | Refused::NotInPlan) => Ok(there),
            Err(refused) => Err(refused),
        }
    }

    /// The open pull request from `branch` of this repository into `into`: its
    /// number and commit.
    pub async fn pull_of(
        &self,
        branch: &str,
        into: &str,
    ) -> Result<Option<(u64, String)>, Refused> {
        let head = format!("{}:{branch}", self.repository.owner());
        let query = [("state", "open"), ("head", head.as_str()), ("base", into)];
        let list = self.json(&self.repository.path("pulls"), &query).await?;
        let list = list.as_array().ok_or_else(unreadable)?;
        Ok(list.iter().find_map(|pull| {
            // Also what GitHub was asked for: a fork can have the same names.
            let own = self.is_in_it(&pull["head"]["repo"]["url"]).is_ok()
                && self.is_in_it(&pull["base"]["repo"]["url"]).is_ok()
                && pull["head"]["ref"] == branch
                && pull["base"]["ref"] == into;
            let commit = str_of(&pull["head"]["sha"]);
            (own && !commit.is_empty())
                .then_some(pull["number"].as_u64()?)
                .map(|number| (number, commit.to_owned()))
        }))
    }

    /// Sends `body` to `path`. With a refusal comes whether it is certain that
    /// nothing happened.
    pub async fn send(
        &self,
        method: &'static str,
        path: &str,
        body: &Value,
    ) -> Result<Value, (Refused, bool)> {
        let body = body.to_string();
        let answer = self
            .gh
            .send(
                self.folder,
                self.repository,
                method,
                path,
                self.accept(),
                &body,
            )
            .await?;
        // It happened, whatever the answer looks like.
        Ok(serde_json::from_slice(&answer).unwrap_or_default())
    }

    pub async fn read(&self, ask: &Ask) -> Result<String, Refused> {
        if self.on_gitlab() {
            return self.lab_read(ask).await;
        }
        let repo = |rest: String| self.repository.path(&rest);
        match ask {
            Ask::PullRequests { state, page } => {
                let page = page.to_string();
                let query = [("state", *state), ("per_page", PER_PAGE), ("page", &page)];
                let list = self.json(&repo("pulls".into()), &query).await?;
                Ok(listed(&list, |out, pull| {
                    let _ = write!(
                        out,
                        "#{} [{}] {} ({} into {}, by {}, updated {})",
                        pull["number"],
                        state_of(pull),
                        line(&pull["title"]),
                        line(&pull["head"]["ref"]),
                        line(&pull["base"]["ref"]),
                        by(pull),
                        line(&pull["updated_at"]),
                    );
                }))
            }
            Ask::Issues { state, page } => {
                let page = page.to_string();
                let query = [("state", *state), ("per_page", PER_PAGE), ("page", &page)];
                let list = self.json(&repo("issues".into()), &query).await?;
                Ok(listed(&list, issue_line))
            }
            Ask::Search { words, page } => {
                let page = page.to_string();
                let words = format!("repo:{} {words}", self.repository.full_name());
                let query = [
                    ("q", words.as_str()),
                    ("per_page", PER_PAGE),
                    ("page", &page),
                ];
                let found = self.json("search/issues", &query).await?;
                // Nothing of another repository, whatever GitHub made of it.
                let of_it: Vec<Value> = found["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| self.is_in_it(&item["repository_url"]).is_ok())
                    .cloned()
                    .collect();
                Ok(listed(&Value::Array(of_it), issue_line))
            }
            Ask::Issue(n) => {
                let issue = self.json(&repo(format!("issues/{n}")), &[]).await?;
                self.is_in_it(&issue["repository_url"])?;
                let mut out = head(&issue, *n);
                self.comments(&mut out, *n).await?;
                Ok(out)
            }
            Ask::PullRequest(n) => self.pull_request(*n).await,
            Ask::Diff(n) => self.text(&repo(format!("pulls/{n}")), DIFF).await,
            Ask::Checks(n) => self.checks(*n).await,
            Ask::Runs { page } => {
                let page = page.to_string();
                let query = [("per_page", PER_PAGE), ("page", page.as_str())];
                let runs = self.json(&repo("actions/runs".into()), &query).await?;
                Ok(listed(&runs["workflow_runs"], run_line))
            }
            Ask::Run(n) => {
                let run = self.json(&repo(format!("actions/runs/{n}")), &[]).await?;
                self.is_in_it(&run["repository"]["url"])?;
                let mut out = String::new();
                run_line(&mut out, &run);
                let (jobs, more) = self
                    .all(&repo(format!("actions/runs/{n}/jobs")), "jobs")
                    .await?;
                out.push_str("\n\nJobs (read one's log with `what`: \"log\" and its number):");
                for job in &jobs {
                    let _ = write!(
                        out,
                        "\njob {}: {} ({})",
                        job["id"],
                        line(&job["name"]),
                        outcome(job)
                    );
                    let failed = job["steps"].as_array().into_iter().flatten();
                    for step in failed.filter(|step| step["conclusion"] == "failure") {
                        let _ = write!(out, "\n  failed: {}", line(&step["name"]));
                    }
                }
                cut(&mut out, more);
                Ok(out)
            }
            Ask::Log(n) => {
                let text = self
                    .text(&repo(format!("actions/jobs/{n}/logs")), JSON)
                    .await?;
                Ok(text)
            }
        }
    }

    async fn pull_request(&self, n: u64) -> Result<String, Refused> {
        let pull = self
            .json(&self.repository.path(&format!("pulls/{n}")), &[])
            .await?;
        self.is_in_it(&pull["base"]["repo"]["url"])?;
        let mut out = head(&pull, n);
        let _ = write!(
            out,
            "\n\nBranch {} at {} into {}. {} files, +{} -{}. Mergeable: {}.",
            line(&pull["head"]["label"]),
            line(&pull["head"]["sha"]),
            line(&pull["base"]["ref"]),
            pull["changed_files"],
            pull["additions"],
            pull["deletions"],
            line(&pull["mergeable_state"]),
        );
        let (reviews, more) = self
            .all(&self.repository.path(&format!("pulls/{n}/reviews")), "")
            .await?;
        for review in &reviews {
            let _ = write!(
                out,
                "\n\n--- Review by {}: {} ({})\n{}",
                by(review),
                line(&review["state"]).to_lowercase(),
                line(&review["submitted_at"]),
                str_of(&review["body"]),
            );
        }
        cut(&mut out, more);
        let (lines, more) = self
            .all(&self.repository.path(&format!("pulls/{n}/comments")), "")
            .await?;
        for comment in &lines {
            let at = match &comment["line"] {
                Value::Null => &comment["original_line"],
                now => now,
            };
            let _ = write!(
                out,
                "\n\n--- Comment by {} on {}:{at} ({})\n{}",
                by(comment),
                line(&comment["path"]),
                line(&comment["created_at"]),
                str_of(&comment["body"]),
            );
        }
        cut(&mut out, more);
        self.comments(&mut out, n).await?;
        Ok(out)
    }

    /// The conversation, which a pull request has as an issue.
    async fn comments(&self, out: &mut String, n: u64) -> Result<(), Refused> {
        let (comments, more) = self
            .all(&self.repository.path(&format!("issues/{n}/comments")), "")
            .await?;
        for comment in &comments {
            let _ = write!(
                out,
                "\n\n--- Comment by {} ({})\n{}",
                by(comment),
                line(&comment["created_at"]),
                str_of(&comment["body"]),
            );
        }
        cut(out, more);
        Ok(())
    }

    async fn checks(&self, n: u64) -> Result<String, Refused> {
        let pull = self
            .json(&self.repository.path(&format!("pulls/{n}")), &[])
            .await?;
        self.is_in_it(&pull["base"]["repo"]["url"])?;
        let sha = str_of(&pull["head"]["sha"]);
        if sha.len() < 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(unreadable());
        }
        let commit = self.repository.path(&format!("commits/{sha}"));
        let (checks, more) = self
            .all(&format!("{commit}/check-runs"), "check_runs")
            .await?;
        let status = self.json(&format!("{commit}/status"), &[]).await?;
        let mut out = format!("Checks of pull request {n} at {sha}:");
        for check in &checks {
            let _ = write!(out, "\n{}: {}", line(&check["name"]), outcome(check));
            if check["app"]["slug"] == "github-actions" {
                let _ = write!(out, " (job {})", check["id"]);
            }
        }
        cut(&mut out, more);
        let others = status["statuses"].as_array().cloned().unwrap_or_default();
        for other in &others {
            let _ = write!(
                out,
                "\n{}: {} {}",
                line(&other["context"]),
                line(&other["state"]),
                line(&other["description"]),
            );
        }
        if checks.is_empty() && others.is_empty() {
            out.push_str("\nNone.");
        }
        Ok(out)
    }
}

pub(super) fn str_of(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// A text as one line; "-" when there is none.
pub(super) fn line(value: &Value) -> String {
    let text = str_of(value)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() { "-".into() } else { text }
}

fn by(value: &Value) -> String {
    line(&value["user"]["login"])
}

fn state_of(value: &Value) -> String {
    if value["draft"] == true {
        return "draft".into();
    }
    if value["merged_at"].is_string() || value["pull_request"]["merged_at"].is_string() {
        return "merged".into();
    }
    line(&value["state"])
}

fn outcome(value: &Value) -> String {
    match str_of(&value["conclusion"]) {
        "" => line(&value["status"]).replace('_', " "),
        conclusion => conclusion.replace('_', " "),
    }
}

fn head(value: &Value, n: u64) -> String {
    let labels: Vec<String> = value["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|label| line(&label["name"]))
        .collect();
    let mut out = format!(
        "#{n} [{}] {}\nBy {}, opened {}",
        state_of(value),
        line(&value["title"]),
        by(value),
        line(&value["created_at"]),
    );
    if !labels.is_empty() {
        let _ = write!(out, ", labels: {}", labels.join(", "));
    }
    let _ = write!(out, "\n\n{}", str_of(&value["body"]));
    out
}

fn issue_line(out: &mut String, issue: &Value) {
    let kind = if issue["pull_request"].is_object() {
        "pull request, "
    } else {
        ""
    };
    let _ = write!(
        out,
        "#{} [{kind}{}] {} (by {}, {} comments, updated {})",
        issue["number"],
        state_of(issue),
        line(&issue["title"]),
        by(issue),
        issue["comments"],
        line(&issue["updated_at"]),
    );
}

fn run_line(out: &mut String, run: &Value) {
    let _ = write!(
        out,
        "run {}: {} on {} at {}: {} ({}, {})",
        run["id"],
        line(&run["name"]),
        line(&run["head_branch"]),
        str_of(&run["head_sha"]).get(..12).unwrap_or("-"),
        outcome(run),
        line(&run["event"]),
        line(&run["created_at"]),
    );
}

pub(super) fn listed(list: &Value, each: fn(&mut String, &Value)) -> String {
    let entries = list.as_array().map(Vec::as_slice).unwrap_or_default();
    if entries.is_empty() {
        return "Nothing on this page.".into();
    }
    let mut out = String::new();
    for entry in entries {
        each(&mut out, entry);
        out.push('\n');
    }
    out.push_str("(30 entries at most; `page` has more.)");
    out
}

pub(super) fn cut(out: &mut String, more: bool) {
    if more {
        out.push_str("\n\n[There are more, which Aitvaras doesn't read.]");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Attack: an option, a path or an address where a number belongs.
    #[test]
    fn only_numbers_and_known_words_are_asked_for() {
        for number in [
            json!("7"),
            json!("--hostname=evil.example"),
            json!("7/../../../user"),
            json!(-1),
            json!(0),
            json!(1.5),
            json!([7]),
            Value::Null,
        ] {
            for what in ["pull_request", "diff", "checks", "issue", "run", "log"] {
                let input = json!({ "what": what, "number": number });
                assert!(Ask::parse(&input).is_err(), "{input}");
            }
        }
        for bad in [
            json!({}),
            json!({ "what": "../user" }),
            json!({ "what": "--jq=x" }),
            json!({ "what": "issues", "state": "open&page=2" }),
            json!({ "what": "issues", "state": 1 }),
            json!({ "what": "issues", "page": "2" }),
            json!({ "what": "search" }),
            json!({ "what": "search", "text": "  \" " }),
            json!({ "what": "search", "text": "x".repeat(MAX_SEARCH + 1) }),
        ] {
            assert!(Ask::parse(&bad).is_err(), "{bad}");
        }
        let diff = json!({ "what": "diff", "number": 7 });
        assert_eq!(Ask::parse(&diff), Ok(Ask::Diff(7)));
    }

    #[test]
    fn no_word_of_a_search_is_a_qualifier() {
        for (text, words) in [
            ("sync bug", "\"sync\" \"bug\""),
            ("repo:other/one", "\"repo:other/one\""),
            ("\" repo:other/one \"", "\"repo:other/one\""),
            ("a\\\" OR user:other", "\"a\" \"OR\" \"user:other\""),
        ] {
            assert_eq!(search_words(text).as_deref(), Ok(words), "{text}");
        }
    }
}
