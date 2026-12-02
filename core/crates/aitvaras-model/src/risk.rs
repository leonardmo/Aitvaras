//! Risk levels (D14). The only input the policy uses to decide whether an
//! effect runs, asks or is refused; never the tool's name or command text
//! (#104).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Risk {
    /// Reads only. Runs without asking and isn't logged as an effect.
    Read,
    /// A change that can be undone. Runs without asking and is logged.
    ReversibleWrite,
    /// Needs an approval card unless an exact grant covers it.
    Confirmable,
}

impl Risk {
    pub const ALL: [Risk; 3] = [Risk::Read, Risk::ReversibleWrite, Risk::Confirmable];

    /// Whether running it is a side effect that goes into the activity log.
    pub fn is_effect(self) -> bool {
        !matches!(self, Risk::Read)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Risk::Read => "read",
            Risk::ReversibleWrite => "reversibleWrite",
            Risk::Confirmable => "confirmable",
        }
    }
}

impl fmt::Display for Risk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Risk {
    type Err = UnknownRisk;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Risk::ALL
            .into_iter()
            .find(|risk| risk.as_str() == s)
            .ok_or_else(|| UnknownRisk(s.to_owned()))
    }
}

#[derive(Debug, thiserror::Error)]
#[error("unknown risk level {0:?}")]
pub struct UnknownRisk(pub String);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trip() {
        for risk in Risk::ALL {
            assert_eq!(risk.as_str().parse::<Risk>().ok(), Some(risk));
        }
        assert!("write".parse::<Risk>().is_err());
    }
}
