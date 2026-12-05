use aitvaras_model::{DecidedBy, Mode, Risk};

/// What the policy says about one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Run it now.
    Run(DecidedBy),
    /// Show an approval card and wait.
    Ask,
}

/// The policy rule (D14). Its only inputs are the mode, the risk level (for
/// MCP tools: the user's mark), whether an exact grant covers this tool
/// definition in this project, and whether the tool always asks. The tool's
/// name, input and command text are deliberately not inputs (#104): a tool
/// called `send_mail_draft` is judged by its risk level like any other.
///
/// | Mode | `read` | `reversibleWrite` | `confirmable` |
/// |---|---|---|---|
/// | Ask | runs | asks | asks |
/// | Auto | runs | runs | asks |
/// | Full access | runs | runs | runs |
///
/// A grant turns "asks" into "runs". A tool that always asks (proposals,
/// D16) asks in every mode, and grants don't cover it.
pub fn decide(mode: Mode, risk: Risk, granted: bool, always_asks: bool) -> Verdict {
    if always_asks {
        return Verdict::Ask;
    }
    let asks = match (mode, risk) {
        (_, Risk::Read) => false,
        (Mode::FullAccess, _) => return Verdict::Run(DecidedBy::FullAccess),
        (Mode::Ask, _) => true,
        (Mode::Auto, Risk::ReversibleWrite) => false,
        (Mode::Auto, Risk::Confirmable) => true,
    };
    match (asks, granted) {
        (false, _) => Verdict::Run(DecidedBy::Policy),
        (true, true) => Verdict::Run(DecidedBy::Grant),
        (true, false) => Verdict::Ask,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table() {
        use Verdict::Ask;
        let run = Verdict::Run(DecidedBy::Policy);
        let full = Verdict::Run(DecidedBy::FullAccess);
        let cases = [
            (Mode::Ask, Risk::Read, run.clone()),
            (Mode::Ask, Risk::ReversibleWrite, Ask),
            (Mode::Ask, Risk::Confirmable, Ask),
            (Mode::Auto, Risk::Read, run.clone()),
            (Mode::Auto, Risk::ReversibleWrite, run.clone()),
            (Mode::Auto, Risk::Confirmable, Ask),
            (Mode::FullAccess, Risk::Read, run),
            (Mode::FullAccess, Risk::ReversibleWrite, full.clone()),
            (Mode::FullAccess, Risk::Confirmable, full),
        ];
        for (mode, risk, expected) in cases {
            assert_eq!(decide(mode, risk, false, false), expected, "{mode} {risk}");
        }
    }

    #[test]
    fn a_grant_runs_what_would_ask_and_nothing_else_changes() {
        for mode in Mode::ALL {
            for risk in Risk::ALL {
                let without = decide(mode, risk, false, false);
                let with = decide(mode, risk, true, false);
                if without == Verdict::Ask {
                    assert_eq!(with, Verdict::Run(DecidedBy::Grant), "{mode} {risk}");
                } else {
                    assert_eq!(with, without, "{mode} {risk}");
                }
            }
        }
    }

    #[test]
    fn always_asks_ignores_mode_and_grants() {
        for mode in Mode::ALL {
            for risk in Risk::ALL {
                for granted in [false, true] {
                    assert_eq!(decide(mode, risk, granted, true), Verdict::Ask);
                }
            }
        }
    }
}
