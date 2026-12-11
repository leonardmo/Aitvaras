use aitvaras_model::{DecidedBy, Mode, Risk};

/// What the policy says about one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Run it now.
    Run(DecidedBy),
    /// Show an approval card and wait.
    Ask,
}

/// What the Auto reviewer said about a call (D33), as the rule takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Review {
    /// No reviewer judged it: the call isn't one it reviews, or the caller
    /// has none (D30's fallback rules then set the risk level).
    NotReviewed,
    Allowed,
    Blocked,
}

/// Whether the reviewer judges a call before the rule decides: changes
/// (`reversibleWrite`) in Auto. Reads run, critical calls and tools that
/// always ask get a card anyway, and in Ask every change has a card.
pub fn reviews(mode: Mode, risk: Risk, always_asks: bool) -> bool {
    mode == Mode::Auto && risk == Risk::ReversibleWrite && !always_asks
}

/// The policy rule (D14). Its only inputs are the mode, the risk level (for
/// MCP tools: the user's mark), whether an exact grant covers this tool
/// definition in this project, whether the tool always asks, and in Auto
/// the reviewer's verdict. The tool's name, input and command text are
/// deliberately not inputs (#104): a tool called `send_mail_draft` is
/// judged by its risk level like any other.
///
/// | Mode | `read` | `reversibleWrite` | `confirmable` |
/// |---|---|---|---|
/// | Ask | runs | asks | asks |
/// | Auto | runs | runs, or the reviewer decides | asks |
/// | Full access | runs | runs | runs |
///
/// A grant turns "asks" into "runs". A tool that always asks (proposals,
/// D16) asks in every mode, and grants don't cover it. A call the reviewer
/// blocked asks even with a grant: a grant covers an agent's tool by name
/// (all of `claude.Bash`), and the reviewer is there to judge the one call.
/// A verdict never creates a grant.
pub fn decide(mode: Mode, risk: Risk, granted: bool, always_asks: bool, review: Review) -> Verdict {
    if always_asks {
        return Verdict::Ask;
    }
    if reviews(mode, risk, always_asks) {
        match review {
            Review::Allowed => return Verdict::Run(DecidedBy::Reviewer),
            Review::Blocked => return Verdict::Ask,
            Review::NotReviewed => {}
        }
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

    const REVIEWS: [Review; 3] = [Review::NotReviewed, Review::Allowed, Review::Blocked];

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
            assert_eq!(
                decide(mode, risk, false, false, Review::NotReviewed),
                expected,
                "{mode} {risk}"
            );
        }
    }

    #[test]
    fn a_grant_runs_what_would_ask_and_nothing_else_changes() {
        for mode in Mode::ALL {
            for risk in Risk::ALL {
                let without = decide(mode, risk, false, false, Review::NotReviewed);
                let with = decide(mode, risk, true, false, Review::NotReviewed);
                if without == Verdict::Ask {
                    assert_eq!(with, Verdict::Run(DecidedBy::Grant), "{mode} {risk}");
                } else {
                    assert_eq!(with, without, "{mode} {risk}");
                }
            }
        }
    }

    #[test]
    fn always_asks_ignores_mode_grants_and_the_reviewer() {
        for mode in Mode::ALL {
            for risk in Risk::ALL {
                for granted in [false, true] {
                    for review in REVIEWS {
                        assert_eq!(decide(mode, risk, granted, true, review), Verdict::Ask);
                    }
                }
            }
        }
    }

    #[test]
    fn the_reviewer_decides_changes_in_auto_and_nothing_else() {
        for granted in [false, true] {
            assert_eq!(
                decide(
                    Mode::Auto,
                    Risk::ReversibleWrite,
                    granted,
                    false,
                    Review::Allowed
                ),
                Verdict::Run(DecidedBy::Reviewer)
            );
            assert_eq!(
                decide(
                    Mode::Auto,
                    Risk::ReversibleWrite,
                    granted,
                    false,
                    Review::Blocked
                ),
                Verdict::Ask,
                "a grant doesn't cover a block"
            );
        }
        for mode in Mode::ALL {
            for risk in Risk::ALL {
                if reviews(mode, risk, false) {
                    assert_eq!((mode, risk), (Mode::Auto, Risk::ReversibleWrite));
                    continue;
                }
                for granted in [false, true] {
                    let plain = decide(mode, risk, granted, false, Review::NotReviewed);
                    for review in REVIEWS {
                        assert_eq!(
                            decide(mode, risk, granted, false, review),
                            plain,
                            "{mode} {risk}: a verdict changes nothing here"
                        );
                    }
                }
            }
        }
    }
}
