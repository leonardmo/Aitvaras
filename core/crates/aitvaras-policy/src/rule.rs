use aitvaras_model::{DecidedBy, Risk};

/// What the policy says about one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Run it now.
    Run(DecidedBy),
    /// Show an approval card and wait.
    Ask,
}

/// The policy rule (D14). Its only inputs are the risk level and whether an
/// exact grant covers this tool definition in this project. The tool's name,
/// input and command text are deliberately not inputs (#104): a tool called
/// `send_mail_draft` is judged by its risk level like any other.
pub fn decide(risk: Risk, granted: bool) -> Verdict {
    match risk {
        Risk::Read | Risk::ReversibleWrite => Verdict::Run(DecidedBy::Policy),
        Risk::Confirmable if granted => Verdict::Run(DecidedBy::Grant),
        Risk::Confirmable => Verdict::Ask,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_confirmable_without_a_grant_asks() {
        for risk in Risk::ALL {
            for granted in [false, true] {
                let asks = decide(risk, granted) == Verdict::Ask;
                assert_eq!(
                    asks,
                    risk == Risk::Confirmable && !granted,
                    "{risk} {granted}"
                );
            }
        }
        assert_eq!(
            decide(Risk::Confirmable, true),
            Verdict::Run(DecidedBy::Grant)
        );
    }
}
