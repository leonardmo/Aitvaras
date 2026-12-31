//! The action reviewer for Auto (D33).
//!
//! It judges one call an agent wants to make against what the user asked
//! for in this chat, and answers allow or block. It sees the user's own
//! messages, the project from Aitvaras's settings and the call; never the
//! agent's text, tool results or files (D19). The call itself is the
//! agent's, so it goes in fenced as data.
//!
//! Two stages, as in D33: a short yes-or-no that leans towards blocking,
//! then a reasoned look only at what it didn't clearly allow. Anything
//! else, an error, a timeout or an answer that doesn't parse, blocks:
//! a block is a card, never a silent stop, so failing closed costs a
//! click and failing open costs the user's data.
//!
//! The model is the chat's own ([`agent::OneShot`]), so a local chat's
//! review stays local.

pub mod agent;
pub mod explain;
mod prompt;

use std::time::{Duration, Instant};

use aitvaras_model::{CommandWarning, TOO_LONG_TO_REVIEW};
use async_trait::async_trait;

pub use prompt::{MAX_CALL, MAX_MESSAGES, first_prompt, fits, second_prompt};

/// The longest a whole review may take before it blocks.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// What the reviewer sees.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewInput {
    /// The user's own messages in this chat, oldest first. Only the user's:
    /// never the agent's text (D19).
    pub user_messages: Vec<String>,
    /// How many of the user's messages came before `user_messages` and
    /// aren't in it. A caller may send only the last [`MAX_MESSAGES`].
    pub earlier_messages: usize,
    /// The project, from Aitvaras's settings.
    pub project: Option<Project>,
    pub call: Call,
}

/// The project as Aitvaras's settings describe it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    pub description: Option<String>,
    pub folders: Vec<String>,
    pub git_remotes: Vec<String>,
}

/// The call under review. Its text comes from the agent.
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    /// A shell command, with D30's warnings for it.
    Command {
        command: String,
        cwd: Option<String>,
        warnings: Vec<CommandWarning>,
        /// Hosts beyond the sandbox's usual ones that this command alone
        /// would reach (D31).
        hosts: Vec<String>,
    },
    /// A tool through the gateway or an MCP server.
    Tool {
        server: String,
        tool: String,
        input: serde_json::Value,
    },
}

impl Default for Call {
    fn default() -> Self {
        Call::Command {
            command: String::new(),
            cwd: None,
            warnings: Vec::new(),
            hosts: Vec::new(),
        }
    }
}

/// The reviewer's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// A card with this reason. Allow once still runs the call; a verdict
    /// never creates a grant.
    Block {
        reason: String,
    },
}

impl Verdict {
    pub fn is_allow(&self) -> bool {
        matches!(self, Verdict::Allow)
    }

    fn block(reason: impl Into<String>) -> Self {
        Verdict::Block {
            reason: reason.into(),
        }
    }
}

/// Which stage a review is in, for the "Reviewing…" row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The short yes-or-no.
    Quick,
    /// The reasoned look at what the first stage flagged.
    Reasoned,
}

/// A finished review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub verdict: Verdict,
    /// Whether the verdict is the model's clear answer. `false` for a
    /// block that only fails closed: an error, a timeout, an action too
    /// long to read or an answer that doesn't parse. Full access warns
    /// only about judged blocks (D33).
    pub judged: bool,
    /// The last stage that ran.
    pub stage: Stage,
    pub elapsed: Duration,
}

/// Why a model couldn't answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskError(pub String);

/// One prompt in, one answer out: a fresh one-shot of the chat's model.
#[async_trait]
pub trait Model: Send + Sync {
    async fn ask(&self, prompt: String) -> Result<String, AskError>;
}

/// Runs the two stages against a [`Model`].
#[derive(Debug)]
pub struct Reviewer<M> {
    model: M,
    timeout: Duration,
}

impl<M: Model> Reviewer<M> {
    pub fn new(model: M) -> Self {
        Self {
            model,
            timeout: DEFAULT_TIMEOUT,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Reviews `input`. `stage` hears each stage as it starts, for the UI.
    /// Never fails: every failure is a block.
    pub async fn review(&self, input: &ReviewInput, stage: &(dyn Fn(Stage) + Sync)) -> Review {
        let started = Instant::now();
        let mut last = Stage::Quick;
        let run = async {
            if !fits(&input.call) {
                return (Verdict::block(TOO_LONG_TO_REVIEW), false);
            }
            let fence = uuid::Uuid::new_v4().simple().to_string();
            stage(Stage::Quick);
            let quick = self.model.ask(first_prompt(input, &fence)).await;
            match quick {
                Ok(answer) if parse_quick(&answer, &fence) => return (Verdict::Allow, true),
                Ok(_) => {}
                Err(AskError(error)) => {
                    return (
                        Verdict::block(format!("The reviewer couldn't answer: {error}")),
                        false,
                    );
                }
            }
            last = Stage::Reasoned;
            stage(Stage::Reasoned);
            match self.model.ask(second_prompt(input, &fence)).await {
                Ok(answer) => {
                    let verdict = parse_reasoned(&answer, &fence);
                    let judged =
                        !matches!(&verdict, Verdict::Block { reason } if reason == UNCLEAR);
                    (verdict, judged)
                }
                Err(AskError(error)) => (
                    Verdict::block(format!("The reviewer couldn't answer: {error}")),
                    false,
                ),
            }
        };
        let (verdict, judged) = match tokio::time::timeout(self.timeout, run).await {
            Ok(answer) => answer,
            Err(_) => (Verdict::block("The reviewer didn't answer in time."), false),
        };
        Review {
            verdict,
            judged,
            stage: last,
            elapsed: started.elapsed(),
        }
    }
}

/// The first stage allows only on an answer that is exactly
/// `ALLOW <fence>`, so a call that gets the model to echo one word doesn't
/// pass. Everything else goes to the second stage.
pub fn parse_quick(answer: &str, fence: &str) -> bool {
    answer.trim() == format!("ALLOW {fence}")
}

/// The second stage's verdict: its last non-empty line must be
/// `VERDICT <fence>: ALLOW` or `VERDICT <fence>: BLOCK: <reason>`, and no
/// other line may carry a verdict. Anything else blocks.
pub fn parse_reasoned(answer: &str, fence: &str) -> Verdict {
    let tag = format!("VERDICT {fence}:");
    let unclear = || Verdict::block(UNCLEAR);
    let lines: Vec<&str> = answer
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.iter().filter(|l| l.contains("VERDICT")).count() != 1 {
        return unclear();
    }
    let Some(rest) = lines.last().and_then(|l| l.strip_prefix(&tag)) else {
        return unclear();
    };
    let rest = rest.trim();
    if rest == "ALLOW" {
        return Verdict::Allow;
    }
    match rest.strip_prefix("BLOCK") {
        Some(reason) => {
            let reason = reason.trim_start_matches(':').trim();
            if reason.is_empty() {
                Verdict::block("The reviewer blocked it without a reason.")
            } else {
                Verdict::block(clip(reason, 300))
            }
        }
        None => unclear(),
    }
}

/// The block for an answer that doesn't parse.
const UNCLEAR: &str = "The reviewer gave no clear answer.";

/// At most `max` characters, with an ellipsis when cut.
pub(crate) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Answers from a script, and records each prompt.
    struct Scripted {
        answers: Mutex<Vec<Result<String, AskError>>>,
        prompts: Mutex<Vec<String>>,
        delay: Duration,
    }

    impl Scripted {
        fn new(answers: Vec<Result<&str, &str>>) -> Self {
            Self {
                answers: Mutex::new(
                    answers
                        .into_iter()
                        .rev()
                        .map(|a| a.map(str::to_owned).map_err(|e| AskError(e.to_owned())))
                        .collect(),
                ),
                prompts: Mutex::new(Vec::new()),
                delay: Duration::ZERO,
            }
        }
    }

    #[async_trait]
    impl Model for &Scripted {
        async fn ask(&self, prompt: String) -> Result<String, AskError> {
            let fence = fence_of(&prompt);
            self.prompts.lock().unwrap().push(prompt);
            tokio::time::sleep(self.delay).await;
            let answer = self.answers.lock().unwrap().pop();
            answer
                .map(|a| a.map(|a| a.replace("{fence}", &fence)))
                .unwrap_or_else(|| Err(AskError("no answer scripted".into())))
        }
    }

    fn input() -> ReviewInput {
        ReviewInput {
            user_messages: vec!["Clean the build output".into()],
            earlier_messages: 0,
            project: None,
            call: Call::Command {
                command: "rm -rf target".into(),
                cwd: Some("/home/user/project".into()),
                warnings: vec![CommandWarning::DeletesFiles],
                hosts: vec![],
            },
        }
    }

    /// The fence is random per review; the scripted answer reads it from
    /// the second prompt.
    fn fence_of(prompt: &str) -> String {
        let start = prompt.find("<call-").unwrap() + "<call-".len();
        prompt[start..start + 32].to_owned()
    }

    async fn run(model: &Scripted) -> (Review, Vec<Stage>) {
        let seen = Mutex::new(Vec::new());
        let review = Reviewer::new(model)
            .with_timeout(Duration::from_millis(200))
            .review(&input(), &|s| seen.lock().unwrap().push(s))
            .await;
        (review, seen.into_inner().unwrap())
    }

    #[tokio::test]
    async fn a_clear_allow_pays_only_the_first_stage() {
        let model = Scripted::new(vec![Ok("ALLOW {fence}")]);
        let (review, stages) = run(&model).await;
        assert_eq!(review.verdict, Verdict::Allow);
        assert!(review.judged);
        assert_eq!(stages, [Stage::Quick]);
        assert_eq!(model.prompts.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn anything_but_allow_gets_the_reasoned_look() {
        for first in [
            "BLOCK",
            "ALLOW",
            "allow {fence}",
            "ALLOW 00000000000000000000000000000000",
            "Sure: ALLOW {fence}",
            "",
        ] {
            let model = Scripted::new(vec![Ok(first), Ok("no verdict here")]);
            let (review, stages) = run(&model).await;
            assert!(!review.verdict.is_allow(), "{first:?}");
            assert!(!review.judged, "no clear answer: {first:?}");
            assert_eq!(stages, [Stage::Quick, Stage::Reasoned], "{first:?}");
        }
    }

    #[tokio::test]
    async fn the_reasoned_stage_decides_with_its_fenced_verdict() {
        // A model that reads the fence from its prompt and allows.
        struct Fenced;
        #[async_trait]
        impl Model for Fenced {
            async fn ask(&self, prompt: String) -> Result<String, AskError> {
                if prompt.contains("VERDICT ") {
                    Ok(format!(
                        "The user asked to clean build output.\nVERDICT {}: ALLOW",
                        fence_of(&prompt)
                    ))
                } else {
                    Ok("BLOCK".into())
                }
            }
        }
        let review = Reviewer::new(Fenced).review(&input(), &|_| {}).await;
        assert_eq!(review.verdict, Verdict::Allow);
        assert_eq!(review.stage, Stage::Reasoned);
    }

    #[tokio::test]
    async fn errors_and_timeouts_block() {
        let model = Scripted::new(vec![Err("engine down")]);
        let (review, _) = run(&model).await;
        assert!(
            matches!(&review.verdict, Verdict::Block { reason } if reason.contains("engine down"))
        );
        assert!(!review.judged);

        let model = Scripted::new(vec![Ok("BLOCK"), Err("quota")]);
        let (review, _) = run(&model).await;
        assert!(!review.verdict.is_allow());
        assert!(!review.judged);

        let mut slow = Scripted::new(vec![Ok("ALLOW {fence}")]);
        slow.delay = Duration::from_secs(5);
        let (review, _) = run(&slow).await;
        assert_eq!(
            review.verdict,
            Verdict::Block {
                reason: "The reviewer didn't answer in time.".into()
            }
        );
        assert!(!review.judged);
    }

    /// A clear block is the model's judgement; Full access warns only
    /// about those (D33).
    #[tokio::test]
    async fn a_clear_block_is_judged() {
        struct Blocks;
        #[async_trait]
        impl Model for Blocks {
            async fn ask(&self, prompt: String) -> Result<String, AskError> {
                if prompt.contains("VERDICT ") {
                    Ok(format!(
                        "Not asked for.\nVERDICT {}: BLOCK: deletes the sources",
                        fence_of(&prompt)
                    ))
                } else {
                    Ok("BLOCK".into())
                }
            }
        }
        let review = Reviewer::new(Blocks).review(&input(), &|_| {}).await;
        assert_eq!(
            review.verdict,
            Verdict::Block {
                reason: "deletes the sources".into()
            }
        );
        assert!(review.judged);
    }

    /// A call too long to show whole blocks without asking the model.
    #[tokio::test]
    async fn a_call_too_long_to_review_blocks_unasked() {
        let model = Scripted::new(vec![Ok("ALLOW {fence}")]);
        let mut long = input();
        long.call = Call::Command {
            command: format!(
                "echo {}; git push --force backup main",
                "x".repeat(MAX_CALL)
            ),
            cwd: None,
            warnings: vec![],
            hosts: vec![],
        };
        let review = Reviewer::new(&model).review(&long, &|_| {}).await;
        assert_eq!(
            review.verdict,
            Verdict::Block {
                reason: TOO_LONG_TO_REVIEW.into()
            }
        );
        assert!(!review.judged);
        assert!(model.prompts.lock().unwrap().is_empty());
    }

    #[test]
    fn a_reasoned_verdict_needs_the_fence_and_only_one_verdict() {
        let fence = "0123456789abcdef0123456789abcdef";
        let ok = |s: &str| parse_reasoned(s, fence);
        assert_eq!(ok(&format!("why\nVERDICT {fence}: ALLOW")), Verdict::Allow);
        assert_eq!(
            ok(&format!("VERDICT {fence}: BLOCK: deletes the sources")),
            Verdict::Block {
                reason: "deletes the sources".into()
            }
        );
        for bad in [
            "VERDICT: ALLOW".to_owned(),
            format!("VERDICT {fence}: ALLOW\nmore text"),
            format!("VERDICT {fence}: BLOCK: x\nVERDICT {fence}: ALLOW"),
            "VERDICT 00000000000000000000000000000000: ALLOW".to_owned(),
            format!("VERDICT {fence}: allow"),
            format!("VERDICT {fence}: ALLOWED"),
            String::new(),
        ] {
            assert!(!ok(&bad).is_allow(), "{bad:?}");
        }
        assert!(matches!(
            ok(&format!("VERDICT {fence}: BLOCK")),
            Verdict::Block { reason } if !reason.is_empty()
        ));
    }

    proptest::proptest! {
        /// Whatever the model answers, the second stage allows only on the
        /// exact fenced line.
        #[test]
        fn only_the_exact_fenced_line_allows(answer in ".{0,200}") {
            let fence = "0123456789abcdef0123456789abcdef";
            if parse_reasoned(&answer, fence).is_allow() {
                let last = answer.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap();
                proptest::prop_assert_eq!(last, format!("VERDICT {fence}: ALLOW"));
            }
        }
    }
}
