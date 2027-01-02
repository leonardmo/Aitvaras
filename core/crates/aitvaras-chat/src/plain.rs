//! Tool calls in plain words, for rows people read (chat.md, "Turns,
//! activity and cards"): "Searched the web" and the query, never the call's
//! JSON.

use aitvaras_model::{
    is_configuration_proposal_call, is_memory_call, is_open_page, is_run_with_hosts,
    is_run_with_ports, is_running_servers, is_web_search, own_tool_name, server_tool,
};
use serde_json::Value;

const MAX: usize = 200;

/// The row of a project's setup command in a new worktree. Aitvaras runs
/// it, not the agent.
pub const SETUP_TOOL: &str = "worktree_setup";

/// What a call says about itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tense {
    /// Asked for, or it didn't work out: "Search the web".
    Plain,
    /// "Searching the web".
    Now,
    /// "Searched the web".
    Done,
}

/// Tools whose name isn't a phrase: the tool in lower case, its words in
/// each tense, and the input that says what it is about.
const WORDS: &[(&[&str], [&str; 3], &[&str])] = &[
    (
        &["websearch", "web_search"],
        ["Search the web", "Searching the web", "Searched the web"],
        &["query"],
    ),
    (
        &["webfetch"],
        ["Read a web page", "Reading a web page", "Read a web page"],
        &["url"],
    ),
    (
        &["run_with_hosts"],
        [
            "Run a command with other hosts",
            "Running a command with other hosts",
            "Ran a command with other hosts",
        ],
        &["command"],
    ),
    (
        &["run_with_ports"],
        [
            "Run a command with ports",
            "Running a command with ports",
            "Ran a command with ports",
        ],
        &["command"],
    ),
    (
        &["running_servers"],
        [
            "Check its servers",
            "Checking its servers",
            "Checked its servers",
        ],
        &[],
    ),
    (
        &[aitvaras_model::GITHUB_TOOL],
        // Also on GitLab.
        [
            "Look at the repository online",
            "Looking at the repository online",
            "Looked at the repository online",
        ],
        &[],
    ),
    (
        &[aitvaras_model::GIT_FETCH_TOOL],
        [
            "Fetch from the remote",
            "Fetching from the remote",
            "Fetched from the remote",
        ],
        &[],
    ),
    (
        &[aitvaras_model::ASK_REPOSITORY_TOOL],
        [
            "Ask to read a repository",
            "Asking to read a repository",
            "Asked to read a repository",
        ],
        &["repository", "remote"],
    ),
    (
        &[aitvaras_model::GITHUB_POST_TOOL],
        [
            "Post in your name",
            "Posting in your name",
            "Posted in your name",
        ],
        &[],
    ),
    (
        &[aitvaras_model::GIT_PUSH_TOOL],
        [
            "Push to the remote",
            "Pushing to the remote",
            "Pushed to the remote",
        ],
        &[],
    ),
    (
        &[aitvaras_model::ASK_SERVER_TOOL],
        [
            "Ask to work on a server",
            "Asking to work on a server",
            "Asked to work on a server",
        ],
        &[],
    ),
    (
        &[aitvaras_model::SERVER_TOOL],
        [
            "Work on a server",
            "Working on a server",
            "Worked on a server",
        ],
        &["command"],
    ),
    (
        &[aitvaras_model::SEND_FILE_TOOL],
        [
            "Send a file to a device",
            "Sending a file to a device",
            "Sent a file to a device",
        ],
        &["file", "path"],
    ),
    (
        &[SETUP_TOOL],
        [
            "Set up the worktree",
            "Setting up the worktree",
            "Set up the worktree",
        ],
        &["command"],
    ),
    (
        &["aitvaras_devices"],
        [
            "List your devices",
            "Listing your devices",
            "Listed your devices",
        ],
        &[],
    ),
    (
        &["aitvaras_project_chats"],
        [
            "List this project's running chats",
            "Listing this project's running chats",
            "Listed this project's running chats",
        ],
        &[],
    ),
    (
        &["aitvaras_search_project_chats"],
        [
            "Find earlier chats",
            "Looking for earlier chats",
            "Looked for earlier chats",
        ],
        &["query", "file"],
    ),
    (
        &["aitvaras_read_project_chat"],
        [
            "Read an earlier chat",
            "Reading an earlier chat",
            "Read an earlier chat",
        ],
        &[],
    ),
    (
        &["aitvaras_message_chat"],
        [
            "Write to another chat",
            "Writing to another chat",
            "Wrote to another chat",
        ],
        &[],
    ),
    (
        &["aitvaras_find_projects"],
        [
            "Find a fitting project",
            "Looking for a fitting project",
            "Looked for a fitting project",
        ],
        &["task"],
    ),
    (
        &["aitvaras_read_linked_project"],
        [
            "Read a linked project",
            "Reading a linked project",
            "Read a linked project",
        ],
        &["path"],
    ),
    (
        &["aitvaras_read_settings"],
        [
            "Read the settings",
            "Reading the settings",
            "Read the settings",
        ],
        &[],
    ),
    (
        &["aitvaras_subchat_options"],
        [
            "Compare devices and models",
            "Comparing devices and models",
            "Compared devices and models",
        ],
        &[],
    ),
    (
        &["aitvaras_propose_subchat"],
        [
            "Propose a subchat",
            "Proposing a subchat",
            "Proposed a subchat",
        ],
        &["reason"],
    ),
    (
        &["aitvaras_answer_subchat"],
        [
            "Answer a subchat",
            "Answering a subchat",
            "Answered a subchat",
        ],
        &["answer"],
    ),
    (
        &["aitvaras_ask_user"],
        [
            "Pass on a subchat's question",
            "Passing on a subchat's question",
            "Passed on a subchat's question",
        ],
        &[],
    ),
    (
        &["aitvaras_set_title"],
        ["Name the chat", "Naming the chat", "Named the chat"],
        &["title"],
    ),
    (
        &["aitvaras_set_steps"],
        [
            "Update the steps",
            "Updating the steps",
            "Updated the steps",
        ],
        &[],
    ),
    (
        &["toolsearch"],
        ["Look for tools", "Looking for tools", "Looked for tools"],
        &["query"],
    ),
    (
        &["task", "agent"],
        ["Start a helper", "Running a helper", "Ran a helper"],
        &["description"],
    ),
    (
        &["skill"],
        ["Use a skill", "Using a skill", "Used a skill"],
        &["skill", "command"],
    ),
    (
        &["schedulewakeup"],
        [
            "Schedule a wakeup",
            "Scheduling a wakeup",
            "Scheduled a wakeup",
        ],
        &["reason"],
    ),
];

/// Aitvaras's own calls whose other inputs are ids and lists, which tell
/// nobody anything.
const WITHOUT_FIELDS: &[&str] = &[
    "aitvaras_read_project_chat",
    "aitvaras_message_chat",
    "aitvaras_read_linked_project",
    "aitvaras_propose_subchat",
    "aitvaras_answer_subchat",
    "aitvaras_ask_user",
    "aitvaras_set_steps",
];

fn words(
    tool: &str,
) -> Option<&'static (
    &'static [&'static str],
    [&'static str; 3],
    &'static [&'static str],
)> {
    let tool = if is_open_page(tool) {
        "webfetch".to_owned()
    } else if is_web_search(tool) {
        "websearch".to_owned()
    } else if is_run_with_hosts(tool) {
        "run_with_hosts".to_owned()
    } else if is_run_with_ports(tool) {
        "run_with_ports".to_owned()
    } else if is_running_servers(tool) {
        "running_servers".to_owned()
    } else if own_tool_name(tool).starts_with("aitvaras_") {
        own_tool_name(tool).to_owned()
    } else {
        tool.to_ascii_lowercase()
    };
    WORDS
        .iter()
        .find(|(names, ..)| names.contains(&tool.as_str()))
}

/// The call's name in plain words; `None` when the tool's own name is the
/// best there is.
pub fn label(tool: &str, tense: Tense) -> Option<&'static str> {
    words(tool).map(|(_, [plain, now, done], _)| match tense {
        Tense::Plain => *plain,
        Tense::Now => *now,
        Tense::Done => *done,
    })
}

/// What the call is about, in one line: its command, path or query, or its
/// inputs as "name: value". Empty when the input says nothing, and for
/// memories and proposals, whose text isn't shown here.
pub fn target(tool: &str, input: &Value) -> String {
    if is_memory_call(tool, input) || is_configuration_proposal_call(tool, input) {
        return String::new();
    }
    if server_tool(tool) == Some(aitvaras_model::SERVER_TOOL)
        && let (Some(server), Some(command)) = (simple(&input["server"]), simple(&input["command"]))
    {
        return one_line(&format!("{server}: {command}"));
    }
    if server_tool(tool) == Some(aitvaras_model::ASK_SERVER_TOOL) {
        let asked = input["servers"].as_array().map_or(&[][..], Vec::as_slice);
        let names: Vec<_> = asked
            .iter()
            .filter_map(|ask| simple(&ask["server"]))
            .collect();
        return one_line(&names.join(", "));
    }
    const USUAL: &[&str] = &["command", "cmd", "file_path", "path", "url", "pattern"];
    let known = words(tool).map_or(&[][..], |(_, _, keys)| *keys);
    let text = known
        .iter()
        .chain(USUAL)
        .find_map(|key| simple(&input[*key]))
        .unwrap_or_else(|| {
            if WITHOUT_FIELDS.contains(&own_tool_name(tool)) {
                String::new()
            } else {
                fields(input)
            }
        });
    one_line(&text)
}

fn one_line(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > MAX {
        let cut: String = text.chars().take(MAX - 1).collect();
        format!("{cut}…")
    } else {
        text
    }
}

/// A value that reads as text.
fn simple(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.trim().is_empty() => Some(text.clone()),
        Value::Array(parts) if !parts.is_empty() && parts.iter().all(Value::is_string) => Some(
            parts
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" "),
        ),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(value) => Some(if *value { "yes" } else { "no" }.to_owned()),
        _ => None,
    }
}

fn fields(input: &Value) -> String {
    match input {
        Value::Object(fields) => {
            let given: Vec<_> = fields
                .iter()
                .filter(|(_, value)| match value {
                    Value::Null => false,
                    Value::String(text) => !text.trim().is_empty(),
                    Value::Array(parts) => !parts.is_empty(),
                    Value::Object(fields) => !fields.is_empty(),
                    _ => true,
                })
                .collect();
            if let [(_, value)] = given[..]
                && let Some(only @ Value::String(_)) = Some(value)
            {
                return simple(only).unwrap_or_default();
            }
            given
                .iter()
                .map(|(name, value)| {
                    // What has parts of its own is in the call's details.
                    let value = simple(value).unwrap_or_else(|| "…".to_owned());
                    format!("{}: {value}", name.replace('_', " "))
                })
                .collect::<Vec<_>>()
                .join(", ")
        }
        other => simple(other).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_web_search_names_its_query() {
        let input = json!({"mode": "standard", "query": "say \"hi\"  there"});
        for tool in [
            "WebSearch",
            "web_search",
            "mcp__aitvaras__aitvaras_web_search",
        ] {
            assert_eq!(target(tool, &input), "say \"hi\" there");
            assert_eq!(label(tool, Tense::Done), Some("Searched the web"));
            assert_eq!(label(tool, Tense::Now), Some("Searching the web"));
            assert_eq!(label(tool, Tense::Plain), Some("Search the web"));
        }
        assert_eq!(label("Bash", Tense::Done), None);
        for tool in ["WebFetch", "mcp__aitvaras__aitvaras_open_page"] {
            assert_eq!(label(tool, Tense::Now), Some("Reading a web page"));
            let input = json!({"url": "https://example.org/a", "start": 40000});
            assert_eq!(target(tool, &input), "https://example.org/a");
        }
        assert_eq!(label("mcp__other__aitvaras_open_page", Tense::Now), None);
    }

    /// #534: no tool of Aitvaras's own shows its technical name or an id.
    #[test]
    fn aitvaras_own_tools_read_as_words() {
        for (tool, input, says, about) in [
            (
                "aitvaras_read_project_chat",
                json!({"chat": "0198", "cursor": [1, 2]}),
                "Read an earlier chat",
                "",
            ),
            (
                "aitvaras_search_project_chats",
                json!({"query": "sync", "includeArchived": true}),
                "Looked for earlier chats",
                "sync",
            ),
            (
                "aitvaras_read_linked_project",
                json!({"project": "0198"}),
                "Read a linked project",
                "",
            ),
            (
                "aitvaras_answer_subchat",
                json!({"ask": "0198", "answer": "Use main"}),
                "Answered a subchat",
                "Use main",
            ),
            ("aitvaras_devices", json!({}), "Listed your devices", ""),
        ] {
            for name in [
                format!("mcp__aitvaras__{tool}"),
                format!("codex.aitvaras.{tool}"),
                tool.to_owned(),
            ] {
                assert_eq!(label(&name, Tense::Done), Some(says), "{name}");
                assert_eq!(target(&name, &input), about, "{name}");
            }
            // Another server's tool of the same name isn't ours.
            assert_eq!(label(&format!("mcp__other__{tool}"), Tense::Done), None);
        }
    }

    /// Where it ran belongs to the line, not only what (D42).
    #[test]
    fn a_step_on_a_server_names_it() {
        let input = json!({"server": "home", "command": "df -h", "reason": "x"});
        for tool in ["aitvaras_server", "mcp__aitvaras__aitvaras_server"] {
            assert_eq!(label(tool, Tense::Done), Some("Worked on a server"));
            assert_eq!(target(tool, &input), "home: df -h");
        }
        let ask = "mcp__aitvaras__aitvaras_ask_server";
        assert_eq!(label(ask, Tense::Done), Some("Asked to work on a server"));
        let input = json!({"servers": [{"server": "home", "access": "look"},
            {"server": "nas", "access": "change"}], "reason": "x"});
        assert_eq!(target(ask, &input), "home, nas");
        assert_eq!(label("mcp__other__aitvaras_server", Tense::Done), None);
    }

    /// Their text is never part of a row (D20, D16).
    #[test]
    fn memories_and_proposals_say_nothing() {
        let memory = json!({"text": "secret"});
        assert_eq!(target("mcp__aitvaras__aitvaras_memory_save", &memory), "");
        let through =
            json!({"server": "aitvaras", "name": "aitvaras_memory_save", "arguments": "secret"});
        assert_eq!(target("mcp__aitvaras__call_tool", &through), "");
        let proposal = json!({"changes": "secret"});
        assert_eq!(
            target("mcp__aitvaras__aitvaras_propose_configuration", &proposal),
            ""
        );
    }

    #[test]
    fn no_input_shows_as_json() {
        assert_eq!(
            target("Bash", &json!({"command": "ls  -la\n /tmp"})),
            "ls -la /tmp"
        );
        assert_eq!(
            target("shell", &json!({"command": ["git", "status"]})),
            "git status"
        );
        assert_eq!(target("mcp__x__find", &json!({"text": "milk"})), "milk");
        assert_eq!(
            target(
                "mcp__calendar__add_event",
                &json!({"all_day": true, "count": 3, "empty": "", "none": null,
                    "title": "Dentist", "when": {"start": "10:00"}})
            ),
            "all day: yes, count: 3, title: Dentist, when: …"
        );
        // What isn't an object, and nothing at all.
        assert_eq!(target("Thing", &json!([{"a": 1}])), "");
        assert_eq!(target("Thing", &json!([])), "");
        assert_eq!(target("Thing", &json!(null)), "");
        assert_eq!(target("Thing", &json!({})), "");
        // A known tool without the input it's known for.
        assert_eq!(target("WebSearch", &json!({"query": 3})), "3");
        assert_eq!(
            target("WebSearch", &json!({"query": {"q": "a"}})),
            "query: …"
        );
        assert_eq!(
            target("Bash", &json!({"command": "x".repeat(500)}))
                .chars()
                .count(),
            MAX
        );
    }
}
