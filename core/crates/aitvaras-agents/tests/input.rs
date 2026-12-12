//! In-text commands and mentions, and the catch-up rule for commands.

use std::path::Path;

use aitvaras_agents::CommandInfo;
use aitvaras_agents::input::{MentionContext, Segment, parse, resolve_paths};

fn commands() -> Vec<CommandInfo> {
    let command = |name: &str, path: Option<&str>, skill: bool| CommandInfo {
        name: name.into(),
        description: String::new(),
        path: path.map(String::from),
        skill,
    };
    vec![
        command("compact", None, false),
        command("review", Some("/p/.claude/commands/review.md"), false),
        command("shout", Some("/p/.claude/skills/shout/SKILL.md"), true),
    ]
}

fn exists(path: &Path) -> bool {
    ["/p/notes.md", "/p/src/main.rs", "/abs/file.txt"].contains(&path.to_str().unwrap_or_default())
}

fn segments(text: &str) -> Vec<Segment> {
    let commands = commands();
    parse(
        text,
        &MentionContext {
            commands: &commands,
            project: Path::new("/p"),
        },
        &exists,
    )
}

fn resolved(text: &str) -> String {
    resolve_paths(&segments(text))
}

#[test]
fn leading_command_stays_as_typed() {
    assert!(
        matches!(segments("/compact").first(), Some(Segment::Command { name, .. }) if name == "compact")
    );
    assert_eq!(resolved("/review the diff"), "/review the diff");
}

#[test]
fn mid_text_command_and_skill_become_full_paths() {
    assert_eq!(
        resolved("please /review this"),
        "please /p/.claude/commands/review.md this"
    );
    assert_eq!(
        resolved("use $shout here"),
        "use /p/.claude/skills/shout/SKILL.md here"
    );
    assert_eq!(
        resolved("(see /review)"),
        "(see /p/.claude/commands/review.md)"
    );
}

#[test]
fn files_resolve_relative_to_the_project() {
    assert_eq!(
        resolved("look at @notes.md and @src/main.rs."),
        "look at /p/notes.md and /p/src/main.rs."
    );
    assert_eq!(resolved("@/abs/file.txt"), "/abs/file.txt");
}

#[test]
fn emails_paths_urls_and_code_stay_text() {
    for text in [
        "mail person@example.org",
        "edit /etc/hosts and /usr/bin",
        "see https://example.org/review",
        "run `/review` or `@notes.md`",
        "```\n/compact\nsee @notes.md\n```",
        "the @missing.md file",
        "costs $5 or $HOME",
        "a/review b",
        "$review is a command, not a skill",
        "@scope/package@1.0",
    ] {
        assert_eq!(segments(text), vec![Segment::Text(text.into())], "{text}");
    }
}

#[test]
fn unknown_commands_stay_text() {
    assert_eq!(
        segments("/unknown thing"),
        vec![Segment::Text("/unknown thing".into())]
    );
}

/// A literal input (the Auto reviewer's prompt, with the agent's call in
/// it) reads nothing from its text: an `@path` that exists stays text, so
/// no file is attached, and neither skills nor commands are picked up.
#[test]
fn a_literal_input_is_sent_as_written() {
    use aitvaras_agents::{InputId, TurnInput};
    let commands = commands();
    let context = MentionContext {
        commands: &commands,
        project: Path::new("/p"),
    };
    let text = "/compact then cat @/abs/file.txt and @notes.md with $shout /review";
    let plain = TurnInput::text(InputId(uuid::Uuid::nil()), text);
    assert!(
        plain
            .segments(&context, &exists)
            .iter()
            .any(|segment| matches!(segment, Segment::File { .. })),
        "a user's message reads its mentions"
    );
    let literal = TurnInput::literal(InputId(uuid::Uuid::nil()), text);
    assert_eq!(
        literal.segments(&context, &exists),
        [Segment::Text(text.into())]
    );
    assert_eq!(resolve_paths(&literal.segments(&context, &exists)), text);
}
