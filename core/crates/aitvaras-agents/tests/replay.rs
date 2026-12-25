//! Every recorded fixture, replayed through its adapter. The snapshots show
//! the normalized events and the transcript rows; review them in the diff
//! after re-recording.

mod common;

use aitvaras_agents::AgentKind::{self, Claude, Codex, Pi};
use common::{replay_scenario, snapshot};

async fn check(kind: AgentKind, name: &str) {
    let run = replay_scenario(kind, name).await;
    let agent = aitvaras_testkit::record::meta_name(kind);
    insta::assert_json_snapshot!(format!("{agent}-{name}"), snapshot(&run));
}

macro_rules! fixtures {
    ($($test:ident: $kind:expr, $name:literal;)*) => {$(
        #[tokio::test(start_paused = true)]
        async fn $test() {
            check($kind, $name).await;
        }
    )*};
}

fixtures! {
    claude_plain: Claude, "plain";
    claude_multi_tool: Claude, "multi-tool";
    claude_approval: Claude, "approval";
    claude_denied: Claude, "denied";
    claude_plan: Claude, "plan";
    claude_question: Claude, "question";
    claude_compaction: Claude, "compaction";
    claude_slash_command: Claude, "slash-command";
    claude_cli_started: Claude, "cli-started";
    codex_plain: Codex, "plain";
    codex_approval: Codex, "approval";
    codex_denied: Codex, "denied";
    codex_multi_tool: Codex, "multi-tool";
    codex_plan: Codex, "plan";
    codex_compaction: Codex, "compaction";
    codex_slash_command: Codex, "slash-command";
    claude_resume: Claude, "resume";
    claude_fork: Claude, "fork";
    claude_policy_switch: Claude, "policy-switch";
    claude_live_output: Claude, "live-output";
    claude_lockdown: Claude, "lockdown";
    codex_resume: Codex, "resume";
    codex_fork: Codex, "fork";
    codex_policy_switch: Codex, "policy-switch";
    codex_live_output: Codex, "live-output";
    codex_lockdown: Codex, "lockdown";
    pi_plain: Pi, "plain";
    pi_multi_tool: Pi, "multi-tool";
    pi_approval: Pi, "approval";
    pi_denied: Pi, "denied";
    pi_plan: Pi, "plan";
    pi_compaction: Pi, "compaction";
    pi_slash_command: Pi, "slash-command";
    pi_resume: Pi, "resume";
    pi_fork: Pi, "fork";
    pi_policy_switch: Pi, "policy-switch";
    pi_live_output: Pi, "live-output";
    pi_lockdown: Pi, "lockdown";
    pi_bad_calls: Pi, "bad-calls";
}
