//! The same on GitLab (#687, #688), through the user's own `glab`.
//!
//! The project is looked up by its name once per call. Everything after that
//! names it by its number, so no rename and no redirect leads elsewhere.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde_json::{Value, json};

use super::gh::Refused;
use super::read::{
    Ask, MAX_PAGES, PER_PAGE, Reader, Sought, cut, line, listed, path_part, str_of, unreadable,
};
use super::write::Line;

/// What of a review with line comments arrived.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReviewFailed {
    /// Nothing of it can be seen by others.
    Nothing(String),
    /// So many of its parts can: first the text, then the lines in order.
    Part(usize, String),
    /// Nobody can tell.
    Unclear(String),
}

/// A project that was looked up.
struct Project {
    /// `projects/` and its number.
    base: String,
    id: u64,
    answer: Value,
}

impl Project {
    fn owns(&self, value: &Value) -> Result<(), Refused> {
        if value["project_id"].as_u64() == Some(self.id) {
            Ok(())
        } else {
            Err(Refused::Other(
                "This is in another project now, which GitLab leads to from here.".into(),
            ))
        }
    }
}

impl Reader<'_> {
    async fn project(&self) -> Result<Project, Refused> {
        let answer = self.json(&self.repository.path(""), &[]).await?;
        let name = str_of(&answer["path_with_namespace"]);
        if !name.eq_ignore_ascii_case(&self.repository.full_name()) {
            return Err(Refused::Other(
                "This project has another name on GitLab now.".into(),
            ));
        }
        let id = answer["id"].as_u64().ok_or_else(unreadable)?;
        Ok(Project {
            base: format!("projects/{id}"),
            id,
            answer,
        })
    }

    async fn merge_request(&self, project: &Project, n: u64) -> Result<Value, Refused> {
        let path = format!("{}/merge_requests/{n}", project.base);
        let request = self.json(&path, &[]).await?;
        project.owns(&request)?;
        Ok(request)
    }

    async fn lab_issue(&self, project: &Project, n: u64) -> Result<Value, Refused> {
        let path = format!("{}/issues/{n}", project.base);
        let issue = self.json(&path, &[]).await?;
        project.owns(&issue)?;
        Ok(issue)
    }

    /// The commit of merge request `n`, or `None` if an issue is meant. Both
    /// count from 1, so the agent says which one if there are both.
    pub(super) async fn lab_commit_of(
        &self,
        n: u64,
        on_request: Option<bool>,
    ) -> Result<Option<String>, Refused> {
        let project = self.project().await?;
        let request = match on_request {
            Some(false) => None,
            _ => match self.merge_request(&project, n).await {
                Ok(request) => Some(request),
                Err(Refused::NotFound) if on_request.is_none() => None,
                Err(refused) => return Err(refused),
            },
        };
        if request.is_none() || on_request.is_none() {
            match (self.lab_issue(&project, n).await, &request) {
                (Ok(_), Some(_)) => {
                    return Err(Refused::Other(format!(
                        "There is an issue {n} and a merge request {n}. Say which with `on`."
                    )));
                }
                (Ok(_), None) => return Ok(None),
                // A project may have its issues turned off.
                (Err(Refused::NotFound), Some(_)) => {}
                (Err(refused), _) => return Err(refused),
            }
        }
        match str_of(&request.unwrap_or_default()["sha"]) {
            "" => Err(unreadable()),
            commit => Ok(Some(commit.to_owned())),
        }
    }

    /// Like [`Reader::find_post`]. Of a review with lines that arrived only in
    /// part nobody can say that it is there, nor that it isn't.
    pub(super) async fn lab_find_post(
        &self,
        sought: &Sought<'_>,
    ) -> Result<Option<String>, Refused> {
        let user = self.json("user", &[]).await?;
        let user = str_of(&user["username"]);
        if user.is_empty() {
            return Err(unreadable());
        }
        let project = self.project().await?;
        let notes = format!(
            "{}/{}/{}/notes",
            project.base,
            kind(sought.on_request),
            sought.number
        );
        // With their fraction of a second cut off, both sort as text.
        let second = |text: &str| text.get(..19).map(str::to_owned);
        let since = second(sought.not_before).ok_or_else(unreadable)?;
        let mut there: Vec<(String, String, u64)> = Vec::new();
        'pages: for page in 1..=MAX_PAGES + 1 {
            if page > MAX_PAGES {
                return Err(unreadable());
            }
            let page = page.to_string();
            let query = [
                ("sort", "desc"),
                ("order_by", "created_at"),
                ("per_page", "100"),
                ("page", page.as_str()),
            ];
            let list = self.json(&notes, &query).await?;
            let list = list.as_array().ok_or_else(unreadable)?;
            for note in list {
                let at = str_of(&note["created_at"]);
                // A server can be set to another time zone.
                if !at.ends_with('Z') {
                    return Err(unreadable());
                }
                if second(at).ok_or_else(unreadable)? < since {
                    break 'pages;
                }
                let own = str_of(&note["author"]["username"]).eq_ignore_ascii_case(user);
                if own && note["system"] != true {
                    let body = str_of(&note["body"]).replace("\r\n", "\n");
                    there.push((
                        place_of(note).0,
                        body.trim().to_owned(),
                        note["id"].as_u64().ok_or_else(unreadable)?,
                    ));
                }
            }
            if list.len() < 100 {
                break;
            }
        }
        let wanted = || {
            [("", sought.text)]
                .into_iter()
                .chain(sought.lines.iter().copied())
        };
        let mut first = None;
        let mut missing = 0;
        for (path, text) in wanted() {
            match (there.iter()).position(|(at, body, _)| at == path && body == text) {
                Some(found) => {
                    let (_, _, id) = there.remove(found);
                    first.get_or_insert(id);
                }
                None => missing += 1,
            }
        }
        match first {
            None => Ok(None),
            Some(_) if missing > 0 => Err(unreadable()),
            Some(id) => {
                let page = self.page(sought.on_request, sought.number);
                Ok(Some(format!("{page}#note_{id}")))
            }
        }
    }

    /// The page of issue or merge request `n`.
    pub(super) fn page(&self, on_request: bool, n: u64) -> String {
        format!("https://{}/-/{}/{n}", self.repository, kind(on_request))
    }

    /// Whether `branch` is protected; `None` when it isn't there and no rule
    /// names it.
    pub(super) async fn lab_is_protected(&self, branch: &str) -> Result<Option<bool>, Refused> {
        let project = self.project().await?;
        let path = format!("{}/repository/branches/{}", project.base, path_part(branch));
        match self.json(&path, &[]).await {
            Ok(answer) => {
                return answer["protected"]
                    .as_bool()
                    .map(Some)
                    .ok_or_else(unreadable);
            }
            Err(Refused::NotFound) => {}
            Err(refused) => return Err(refused),
        }
        let path = format!("{}/protected_branches", project.base);
        let (rules, more) = self.all(&path, "").await?;
        if rules
            .iter()
            .any(|rule| matches(str_of(&rule["name"]), branch))
        {
            return Ok(Some(true));
        }
        if more { Err(unreadable()) } else { Ok(None) }
    }

    /// The file its pipelines come from when that isn't the usual one; an
    /// empty name when nobody can tell.
    pub(super) async fn custom_ci(&self) -> Option<String> {
        let project = self.project().await.ok();
        match project
            .as_ref()
            .and_then(|one| one.answer.get("ci_config_path"))
        {
            Some(Value::Null) => None,
            Some(Value::String(path)) => {
                (!matches!(path.as_str(), "" | ".gitlab-ci.yml")).then(|| path.clone())
            }
            _ => Some(String::new()),
        }
    }

    /// Posts a comment. With a refusal comes whether it is certain that
    /// nothing happened.
    pub(super) async fn lab_comment(
        &self,
        on_request: bool,
        n: u64,
        text: &str,
    ) -> Result<String, (Refused, bool)> {
        let project = self.project().await.map_err(|refused| (refused, true))?;
        let path = format!("{}/{}/{n}/notes", project.base, kind(on_request));
        let answer = self.send("POST", &path, &json!({ "body": text })).await?;
        let page = self.page(on_request, n);
        Ok(match answer["id"].as_u64() {
            Some(id) => format!("{page}#note_{id}"),
            None => page,
        })
    }

    /// Posts a review with comments on lines. All of it is written as drafts
    /// first, which only the user sees, so a comment GitLab refuses stops it
    /// before anybody else sees a part. Each draft is published by itself: the
    /// request for all of them would take along what the user has written.
    pub(super) async fn lab_review(
        &self,
        n: u64,
        commit: &str,
        text: &str,
        lines: &[Line],
    ) -> Result<(), ReviewFailed> {
        let nothing = |refused: Refused| ReviewFailed::Nothing(refused.words_on_gitlab());
        let project = self.project().await.map_err(nothing)?;
        let request = self.merge_request(&project, n).await.map_err(nothing)?;
        let base = format!("{}/merge_requests/{n}", project.base);
        let refs = &request["diff_refs"];
        if refs["head_sha"] != commit {
            return Err(ReviewFailed::Nothing(
                "The merge request has other commits by now.".into(),
            ));
        }
        let (files, more) = self
            .all(&format!("{base}/diffs"), "")
            .await
            .map_err(nothing)?;
        let mut wanted = vec![json!({ "note": text })];
        for line in lines {
            let Some(mut position) = position(&files, line) else {
                let cut = if more { " that Aitvaras reads" } else { "" };
                return Err(ReviewFailed::Nothing(format!(
                    "Line {} of {} isn't among the changes{cut}.",
                    line.line, line.path
                )));
            };
            position["position_type"] = json!("text");
            for key in ["base_sha", "head_sha", "start_sha"] {
                position[key] = refs[key].clone();
            }
            wanted.push(json!({ "note": line.text, "position": position }));
        }

        let drafts = format!("{base}/draft_notes");
        let before = self.drafts(&drafts).await.map_err(nothing)?;
        let before: BTreeSet<u64> = before.into_keys().collect();
        let mut ours = Vec::new();
        for draft in &wanted {
            let why = match self.send("POST", &drafts, draft).await {
                Ok(answer) => match answer["id"].as_u64() {
                    Some(id) => {
                        ours.push(id);
                        continue;
                    }
                    None => unreadable(),
                },
                Err((refused, _)) => refused,
            };
            let left = self.clean_up(&drafts, &before, &wanted).await;
            return Err(ReviewFailed::Nothing(format!(
                "{}{left}",
                why.words_on_gitlab()
            )));
        }
        for (done, id) in ours.iter().enumerate() {
            let draft = format!("{drafts}/{id}");
            let publish = format!("{draft}/publish");
            let Err((refused, _)) = self.send("PUT", &publish, &json!({})).await else {
                continue;
            };
            // A draft that was published is gone. One that is still there
            // may be published in a moment, unless it can be deleted.
            let clear = match self.json(&draft, &[]).await {
                Err(Refused::NotFound) => continue,
                Ok(_) => self.send("DELETE", &draft, &json!({})).await.is_ok(),
                Err(_) => false,
            };
            let left = self.clean_up(&drafts, &before, &wanted).await;
            let why = format!("{}{left}", refused.words_on_gitlab());
            return Err(match (clear, done) {
                (false, _) => ReviewFailed::Unclear(why),
                (true, 0) => ReviewFailed::Nothing(why),
                (true, done) => ReviewFailed::Part(done, why),
            });
        }
        Ok(())
    }

    /// The user's drafts at this merge request, by number.
    async fn drafts(&self, path: &str) -> Result<BTreeMap<u64, String>, Refused> {
        let (drafts, more) = self.all(path, "").await?;
        if more {
            return Err(unreadable());
        }
        (drafts.iter())
            .map(|draft| {
                let id = draft["id"].as_u64().ok_or_else(unreadable)?;
                Ok((id, str_of(&draft["note"]).trim().to_owned()))
            })
            .collect()
    }

    /// Deletes the drafts of a review that wasn't posted, and only those.
    /// Words for when some may be left.
    async fn clean_up(&self, path: &str, before: &BTreeSet<u64>, wanted: &[Value]) -> &'static str {
        let mut left = true;
        if let Ok(drafts) = self.drafts(path).await {
            left = false;
            for (id, text) in drafts {
                let ours = !before.contains(&id) && wanted.iter().any(|one| one["note"] == text);
                if ours {
                    let draft = format!("{path}/{id}");
                    left |= self.send("DELETE", &draft, &json!({})).await.is_err();
                }
            }
        }
        if left {
            " Drafts of it may be left at the merge request, which only the user sees. Tell them \
             to delete those there."
        } else {
            ""
        }
    }

    pub(super) async fn lab_read(&self, ask: &Ask) -> Result<String, Refused> {
        let project = self.project().await?;
        let base = &project.base;
        match ask {
            Ask::PullRequests { state, page } => {
                let path = format!("{base}/merge_requests");
                // Merged ones are closed, too, which GitLab lists apart.
                let states: &[&str] = match *state {
                    "open" => &["opened"],
                    "closed" => &["merged", "closed"],
                    _ => &["all"],
                };
                let list = self.in_states(&path, states, *page).await?;
                Ok(listed(&list, request_line))
            }
            Ask::Issues { state, page } => {
                let states: &[&str] = match *state {
                    "open" => &["opened"],
                    "closed" => &["closed"],
                    _ => &["all"],
                };
                let path = format!("{base}/issues");
                let list = self.in_states(&path, states, *page).await?;
                Ok(listed(&list, lab_issue_line))
            }
            Ask::Search { words, page } => {
                let page = page.to_string();
                let query = [
                    ("search", words.as_str()),
                    ("per_page", PER_PAGE),
                    ("page", &page),
                ];
                let issues = self.json(&format!("{base}/issues"), &query).await;
                let issues = match issues {
                    // Turned off in this project.
                    Err(Refused::NotFound) => json!([]),
                    issues => issues?,
                };
                let requests = self.json(&format!("{base}/merge_requests"), &query).await?;
                Ok(format!(
                    "Issues:\n{}\n\nMerge requests:\n{}",
                    listed(&issues, lab_issue_line),
                    listed(&requests, request_line)
                ))
            }
            Ask::Issue(n) => {
                let issue = self.lab_issue(&project, *n).await?;
                let mut out = lab_head(&issue, *n);
                self.notes(&mut out, &format!("{base}/issues/{n}")).await?;
                Ok(out)
            }
            Ask::PullRequest(n) => {
                let request = self.merge_request(&project, *n).await?;
                let path = format!("{base}/merge_requests/{n}");
                let mut out = lab_head(&request, *n);
                let _ = write!(
                    out,
                    "\n\nBranch {} at {} into {}. {} files. Mergeable: {}.",
                    line(&request["source_branch"]),
                    line(&request["sha"]),
                    line(&request["target_branch"]),
                    line(&request["changes_count"]),
                    line(&request["detailed_merge_status"]).replace('_', " "),
                );
                match self.json(&format!("{path}/approvals"), &[]).await {
                    Ok(approvals) => {
                        for one in approvals["approved_by"].as_array().into_iter().flatten() {
                            let _ =
                                write!(out, "\nApproved by {}.", line(&one["user"]["username"]));
                        }
                    }
                    Err(Refused::NotFound) => {}
                    Err(refused) => return Err(refused),
                }
                self.notes(&mut out, &path).await?;
                Ok(out)
            }
            Ask::Diff(n) => {
                self.merge_request(&project, *n).await?;
                let path = format!("{base}/merge_requests/{n}/diffs");
                let (files, more) = self.all(&path, "").await?;
                let mut out = String::new();
                for file in &files {
                    let none = Value::from("/dev/null");
                    let (old, new) = (&file["old_path"], &file["new_path"]);
                    let _ = write!(
                        out,
                        "diff --git a/{} b/{}\n--- {}\n+++ {}\n{}",
                        line(old),
                        line(new),
                        line(if file["new_file"] == true { &none } else { old }),
                        line(if file["deleted_file"] == true {
                            &none
                        } else {
                            new
                        }),
                        str_of(&file["diff"]),
                    );
                    if file["too_large"] == true || file["collapsed"] == true {
                        out.push_str("[GitLab doesn't show this file's changes: too long.]\n");
                    }
                }
                cut(&mut out, more);
                Ok(out)
            }
            Ask::Checks(n) => self.lab_checks(&project, *n).await,
            Ask::Runs { page } => {
                let page = page.to_string();
                let query = [("per_page", PER_PAGE), ("page", page.as_str())];
                let runs = self.json(&format!("{base}/pipelines"), &query).await?;
                Ok(listed(&runs, pipeline_line))
            }
            Ask::Run(n) => {
                let path = format!("{base}/pipelines/{n}");
                let pipeline = self.json(&path, &[]).await?;
                project.owns(&pipeline)?;
                let mut out = String::new();
                pipeline_line(&mut out, &pipeline);
                out.push_str("\n\nJobs (read one's log with `what`: \"log\" and its number):");
                self.jobs(&mut out, &project, *n).await?;
                Ok(out)
            }
            Ask::Log(n) => {
                let job = format!("{base}/jobs/{n}");
                self.text(&format!("{job}/trace"), "text/plain").await
            }
        }
    }

    /// A page of a list, for each of `states`.
    async fn in_states(&self, path: &str, states: &[&str], page: u64) -> Result<Value, Refused> {
        let page = page.to_string();
        let mut all = Vec::new();
        for state in states {
            let query = [("state", *state), ("per_page", PER_PAGE), ("page", &page)];
            let list = self.json(path, &query).await?;
            all.extend(list.as_array().cloned().ok_or_else(unreadable)?);
        }
        Ok(Value::Array(all))
    }

    /// What people wrote, without GitLab's own lines about what they did.
    async fn notes(&self, out: &mut String, path: &str) -> Result<(), Refused> {
        let path = format!("{path}/notes");
        let mut more = true;
        for page in 1..=MAX_PAGES {
            let page = page.to_string();
            let query = [("sort", "asc"), ("per_page", "100"), ("page", &page)];
            let notes = self.json(&path, &query).await?;
            let notes = notes.as_array().ok_or_else(unreadable)?;
            for note in notes.iter().filter(|note| note["system"] != true) {
                let (path, at) = place_of(note);
                let on = if path.is_empty() {
                    String::new()
                } else {
                    format!(" on {}:{at}", line(&json!(path)))
                };
                let resolved = if note["resolved"] == true {
                    ", resolved"
                } else {
                    ""
                };
                let _ = write!(
                    out,
                    "\n\n--- Comment by {}{on} ({}{resolved})\n{}",
                    line(&note["author"]["username"]),
                    line(&note["created_at"]),
                    str_of(&note["body"]),
                );
            }
            if notes.len() < 100 {
                more = false;
                break;
            }
        }
        cut(out, more);
        Ok(())
    }

    async fn lab_checks(&self, project: &Project, n: u64) -> Result<String, Refused> {
        let request = self.merge_request(project, n).await?;
        let sha = str_of(&request["sha"]);
        if sha.len() < 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(unreadable());
        }
        let mut out = format!("Checks of merge request {n} at {sha}:");
        let pipeline = &request["head_pipeline"];
        let mut jobs = BTreeSet::new();
        if let Some(id) = pipeline["id"].as_u64() {
            out.push('\n');
            pipeline_line(&mut out, pipeline);
            // A fork's pipeline runs there, which nobody allowed.
            if project.owns(pipeline).is_ok() {
                jobs = self.jobs(&mut out, project, id).await?;
            } else {
                out.push_str("\n(It runs in another project, so its jobs aren't shown.)");
            }
        }
        let path = format!("{}/repository/commits/{sha}/statuses", project.base);
        let (statuses, more) = match self.all(&path, "").await {
            // The commit of a fork.
            Err(Refused::NotFound) => (Vec::new(), false),
            statuses => statuses?,
        };
        // Also what other services say. A job is in both lists.
        let others: Vec<&Value> = (statuses.iter())
            .filter(|one| one["id"].as_u64().is_none_or(|id| !jobs.contains(&id)))
            .collect();
        for other in &others {
            let _ = write!(
                out,
                "\n{}: {} {}",
                line(&other["name"]),
                line(&other["status"]),
                line(&other["description"]),
            );
        }
        cut(&mut out, more);
        if pipeline["id"].is_null() && others.is_empty() {
            out.push_str("\nNone.");
        }
        Ok(out)
    }

    /// Adds a pipeline's jobs, and gives back their numbers.
    async fn jobs(
        &self,
        out: &mut String,
        project: &Project,
        pipeline: u64,
    ) -> Result<BTreeSet<u64>, Refused> {
        let path = format!("{}/pipelines/{pipeline}", project.base);
        let (jobs, more) = self.all(&format!("{path}/jobs"), "").await?;
        for job in &jobs {
            let _ = write!(
                out,
                "\njob {}: {} ({})",
                job["id"],
                line(&job["name"]),
                line(&job["status"]).replace('_', " ")
            );
            if job["allow_failure"] == true && job["status"] == "failed" {
                out.push_str(", which may fail");
            }
            if let Some(why) = job["failure_reason"].as_str() {
                let _ = write!(out, "\n  failed: {}", line(&json!(why)).replace('_', " "));
            }
        }
        // Jobs that start a pipeline of their own are in a list apart.
        let (bridges, more_bridges) = match self.all(&format!("{path}/bridges"), "").await {
            Err(Refused::NotFound) => (Vec::new(), false),
            bridges => bridges?,
        };
        for bridge in &bridges {
            let started = &bridge["downstream_pipeline"];
            let _ = write!(
                out,
                "\n{} ({})",
                line(&bridge["name"]),
                line(&bridge["status"]).replace('_', " ")
            );
            if project.owns(started).is_ok() {
                let _ = write!(out, ": run {}", started["id"]);
            }
        }
        cut(out, more || more_bridges);
        Ok(jobs.iter().filter_map(|job| job["id"].as_u64()).collect())
    }
}

/// Where GitLab keeps it.
fn kind(on_request: bool) -> &'static str {
    if on_request {
        "merge_requests"
    } else {
        "issues"
    }
}

/// The file and line a comment is on; both empty for one on the whole.
fn place_of(note: &Value) -> (String, String) {
    let position = &note["position"];
    if let Some(new) = position["new_line"].as_u64() {
        (str_of(&position["new_path"]).to_owned(), new.to_string())
    } else {
        let old = position["old_line"].as_u64();
        (
            str_of(&position["old_path"]).to_owned(),
            old.map_or_else(String::new, |old| old.to_string()),
        )
    }
}

/// Where a line stands for GitLab: a line that didn't change has a number on
/// both sides, and GitLab wants both. `None` when the changes don't show it.
fn position(files: &[Value], line: &Line) -> Option<Value> {
    let side = if line.old { "old_path" } else { "new_path" };
    let file = files.iter().find(|file| file[side] == line.path.as_str())?;
    let (mut old, mut new) = (0, 0);
    for text in str_of(&file["diff"]).split('\n') {
        let (is_old, is_new) = match text.as_bytes().first() {
            Some(b'@') => {
                (old, new) = starts_of(text)?;
                continue;
            }
            Some(b'-') => (true, false),
            Some(b'+') => (false, true),
            Some(b' ') => (true, true),
            _ => continue,
        };
        let here = if line.old {
            is_old && old == line.line
        } else {
            is_new && new == line.line
        };
        if here {
            let mut position = json!({
                "old_path": file["old_path"],
                "new_path": file["new_path"],
            });
            if is_old {
                position["old_line"] = json!(old);
            }
            if is_new {
                position["new_line"] = json!(new);
            }
            return Some(position);
        }
        old += u64::from(is_old);
        new += u64::from(is_new);
    }
    None
}

/// The first lines of a hunk: 4 and 5 in `@@ -4,2 +5,3 @@`.
fn starts_of(hunk: &str) -> Option<(u64, u64)> {
    let mut words = hunk.split(' ').skip(1);
    let mut start = |sign: char| {
        let word = words.next()?.strip_prefix(sign)?;
        word.split(',').next()?.parse().ok()
    };
    Some((start('-')?, start('+')?))
}

/// Whether a protected branch's name, in which `*` is any text, covers
/// `branch`.
fn matches(rule: &str, branch: &str) -> bool {
    let mut parts = rule.split('*');
    let Some(mut rest) = parts.next().and_then(|first| branch.strip_prefix(first)) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

fn lab_state(value: &Value) -> String {
    if value["draft"] == true && value["state"] == "opened" {
        return "draft".into();
    }
    match str_of(&value["state"]) {
        "opened" => "open".into(),
        _ => line(&value["state"]),
    }
}

fn lab_head(value: &Value, n: u64) -> String {
    let labels: Vec<String> = (value["labels"].as_array().into_iter())
        .flatten()
        .map(line)
        .collect();
    let mut out = format!(
        "{n} [{}] {}\nBy {}, opened {}",
        lab_state(value),
        line(&value["title"]),
        line(&value["author"]["username"]),
        line(&value["created_at"]),
    );
    if !labels.is_empty() {
        let _ = write!(out, ", labels: {}", labels.join(", "));
    }
    let _ = write!(out, "\n\n{}", str_of(&value["description"]));
    out
}

fn request_line(out: &mut String, request: &Value) {
    let _ = write!(
        out,
        "!{} [{}] {} ({} into {}, by {}, updated {})",
        request["iid"],
        lab_state(request),
        line(&request["title"]),
        line(&request["source_branch"]),
        line(&request["target_branch"]),
        line(&request["author"]["username"]),
        line(&request["updated_at"]),
    );
}

fn lab_issue_line(out: &mut String, issue: &Value) {
    let _ = write!(
        out,
        "#{} [{}] {} (by {}, {} comments, updated {})",
        issue["iid"],
        lab_state(issue),
        line(&issue["title"]),
        line(&issue["author"]["username"]),
        issue["user_notes_count"],
        line(&issue["updated_at"]),
    );
}

fn pipeline_line(out: &mut String, pipeline: &Value) {
    let _ = write!(
        out,
        "run {}: on {} at {}: {} ({}, {})",
        pipeline["id"],
        line(&pipeline["ref"]),
        str_of(&pipeline["sha"]).get(..12).unwrap_or("-"),
        line(&pipeline["status"]).replace('_', " "),
        line(&pipeline["source"]),
        line(&pipeline["created_at"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_has_its_numbers_on_both_sides_where_nothing_changed() {
        let diff = "@@ -4,3 +4,4 @@ fn x()\n same\n-old\n+new\n+more\n last\n\
                    @@ -20 +21 @@\n-a\n+b\n\\ No newline at end of file\n";
        let files = [json!({ "old_path": "a.rs", "new_path": "b.rs", "diff": diff })];
        let at = |path: &str, line, old| {
            let line = Line {
                path: path.into(),
                line,
                old,
                text: "x".into(),
            };
            position(&files, &line).map(|at| (at["old_line"].as_u64(), at["new_line"].as_u64()))
        };
        for (path, line, old, is) in [
            ("b.rs", 4, false, Some((Some(4), Some(4)))),
            ("b.rs", 5, false, Some((None, Some(5)))),
            ("b.rs", 7, false, Some((Some(6), Some(7)))),
            ("b.rs", 21, false, Some((None, Some(21)))),
            ("a.rs", 5, true, Some((Some(5), None))),
            ("a.rs", 6, true, Some((Some(6), Some(7)))),
            ("a.rs", 20, true, Some((Some(20), None))),
            // Not in the changes.
            ("b.rs", 8, false, None),
            ("b.rs", 3, false, None),
            ("a.rs", 4, false, None),
            ("c.rs", 4, false, None),
        ] {
            assert_eq!(at(path, line, old), is, "{path}:{line} {old}");
        }
    }

    #[test]
    fn a_rule_covers_the_branches_its_stars_reach() {
        for (rule, branch, is) in [
            ("main", "main", true),
            ("main", "main2", false),
            ("release/*", "release/1/x", true),
            ("*-stable", "1-stable", true),
            ("*-stable", "1-stable-2", false),
            ("a*b*c", "a1b2c", true),
            ("a*b*c", "ac", false),
            ("ab*ba", "aba", false),
            ("*", "any", true),
            ("", "any", false),
        ] {
            assert_eq!(matches(rule, branch), is, "{rule} {branch}");
        }
    }
}
