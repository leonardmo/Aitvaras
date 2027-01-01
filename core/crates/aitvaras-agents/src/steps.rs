//! Aitvaras's own step list, for agents without one: Claude Code offers
//! none with `-p`, Pi has none. The agent sends the whole list with a tool of
//! the gateway, which only checks it and answers. The adapter reads the same
//! call from the agent's own output and makes it `PlanUpdated`, as Codex's
//! plan is. So a list always belongs to the chat whose agent wrote it, and a
//! call has no side effect that would need the policy (D14).

use aitvaras_model::is_memory_write;
use aitvaras_model::usage::plain_name;
use serde_json::Value;

use crate::event::{PlanStep, StepStatus};
use crate::launch::{GATEWAY_SERVER, SET_STEPS_TOOL};

/// The most steps of one list, and the most characters of one step.
pub const MOST_STEPS: usize = 30;
pub const STEP_LENGTH: usize = 200;

/// Whether `tool`, as the CLI names it, is the gateway's step list.
pub fn is_call(tool: &str) -> bool {
    tool.strip_prefix("mcp__")
        .and_then(|rest| rest.strip_prefix(GATEWAY_SERVER))
        .and_then(|rest| rest.strip_prefix("__"))
        == Some(SET_STEPS_TOOL)
}

/// Whether a call leaves an answer before it the answer: this list, or a
/// change to a memory. Any other call may be what the text only announced.
pub fn keeps_answer(tool: &str, input: &Value) -> bool {
    is_call(tool) || is_memory_write(tool, input)
}

/// Whether the text in one message with these calls may be the answer: what they
/// do is over with it. A list with something left to do isn't.
pub fn may_end_with<'a>(mut calls: impl Iterator<Item = (&'a str, &'a Value)>) -> bool {
    calls.all(|(tool, input)| {
        is_memory_write(tool, input)
            || is_call(tool)
                && read(input).is_ok_and(|steps| {
                    steps
                        .iter()
                        .all(|step| step.status == StepStatus::Completed)
                })
    })
}

/// The list in a call. One bad step refuses all of it, rather than showing
/// half a list. A long text is cut.
///
/// # Errors
///
/// What is wrong with it, for the agent.
pub fn read(input: &Value) -> Result<Vec<PlanStep>, String> {
    let steps = input["steps"]
        .as_array()
        .ok_or("`steps` must be a list of steps.")?;
    if steps.is_empty() || steps.len() > MOST_STEPS {
        return Err(format!("Send 1 to {MOST_STEPS} steps."));
    }
    steps
        .iter()
        .map(|step| {
            let text = step["text"]
                .as_str()
                .and_then(|text| plain_name(text, STEP_LENGTH))
                .ok_or("Every step needs a `text`.")?;
            let status = match step["status"].as_str() {
                Some("pending") => StepStatus::Pending,
                Some("in_progress") => StepStatus::InProgress,
                Some("done" | "completed") => StepStatus::Completed,
                _ => return Err("A step's `status` is pending, in_progress or done.".into()),
            };
            Ok(PlanStep { text, status })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_gateways_tool_is_the_step_list() {
        assert!(is_call("mcp__aitvaras__aitvaras_set_steps"));
        for other in [
            "aitvaras_set_steps",
            "mcp__other__aitvaras_set_steps",
            "mcp__aitvaras__other__aitvaras_set_steps",
            "mcp__aitvaras_set_steps",
        ] {
            assert!(!is_call(other), "{other}");
        }
    }

    #[test]
    fn a_step_is_one_plain_short_line() {
        let long = "x".repeat(5000);
        let steps = read(&json!({"steps": [
            {"text": " Read\n\u{202e}the \u{7}file ", "status": "done"},
            {"text": long, "status": "in_progress"},
            {"text": "**Test**", "status": "pending", "more": 1},
        ]}))
        .unwrap();
        assert_eq!(steps[0].text, "Read the file");
        assert_eq!(steps[0].status, StepStatus::Completed);
        assert_eq!(steps[1].text.chars().count(), STEP_LENGTH);
        assert_eq!(steps[2].text, "**Test**");
    }

    #[test]
    fn garbage_is_refused_whole() {
        let good = json!({"text": "Read", "status": "done"});
        for bad in [
            json!(null),
            json!("Read"),
            json!({}),
            json!({"steps": "Read"}),
            json!({"steps": []}),
            json!({"steps": vec![good.clone(); MOST_STEPS + 1]}),
            json!({"steps": [good.clone(), "Test"]}),
            json!({"steps": [good.clone(), {"text": "Test"}]}),
            json!({"steps": [good.clone(), {"text": "Test", "status": "failed"}]}),
            json!({"steps": [good.clone(), {"text": " \u{200b}\n", "status": "done"}]}),
            json!({"steps": [good, {"text": 4, "status": "done"}]}),
        ] {
            assert!(read(&bad).is_err(), "{bad}");
        }
    }
}
