//! `aitvaras-record <claude|codex|pi|all> [scenario]`
//!
//! Re-records fixtures from the installed CLIs in the recording profile
//! (`$AITVARAS_RECORD_HOME`, default `~/.aitvaras-record`). Writes
//! `fixtures/<agent>/<scenario>.jsonl`; run `make privacy` before committing.
//! Spends a little usage on the cheapest models. Pi's model is a scripted
//! one; its binary is `$AITVARAS_PI_BINARY`.

use std::io::Write;
use std::process::ExitCode;

use aitvaras_agents::AgentKind;
use aitvaras_testkit::fixture::fixtures_dir;
use aitvaras_testkit::{record, scenario};

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let agents: Vec<AgentKind> = match args.first().map(String::as_str) {
        Some("claude") => vec![AgentKind::Claude],
        Some("codex") => vec![AgentKind::Codex],
        Some("pi") => vec![AgentKind::Pi],
        Some("all") => AgentKind::ALL.to_vec(),
        _ => {
            let _ = writeln!(
                std::io::stderr(),
                "usage: aitvaras-record <claude|codex|pi|all> [scenario]"
            );
            return ExitCode::from(2);
        }
    };
    let only = args.get(1);
    let mut failed = false;
    for scenario in scenario::all() {
        if !agents.contains(&scenario.agent) || only.is_some_and(|name| name != scenario.name) {
            continue;
        }
        let agent = record::meta_name(scenario.agent);
        let _ = writeln!(std::io::stderr(), "recording {agent}/{} …", scenario.name);
        match record::record(&scenario).await {
            Ok(fixture) => {
                let path = fixtures_dir()
                    .join(agent)
                    .join(format!("{}.jsonl", scenario.name));
                if let Err(error) = std::fs::write(&path, fixture.to_jsonl()) {
                    let _ = writeln!(std::io::stderr(), "  {}: {error}", path.display());
                    failed = true;
                } else {
                    let _ = writeln!(std::io::stderr(), "  wrote {}", path.display());
                }
            }
            Err(error) => {
                let _ = writeln!(std::io::stderr(), "  failed: {error}");
                failed = true;
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
