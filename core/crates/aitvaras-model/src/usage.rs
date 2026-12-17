//! Subscription usage limits, as an agent CLI reports them.

use serde::{Deserialize, Serialize};

/// How much of one limit is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitWindow {
    /// 0 to 100.
    pub used_percent: u8,
    /// Unix seconds.
    pub resets_at: Option<u64>,
    /// How long the window is, in seconds; `None` when the CLI didn't say.
    #[serde(default)]
    pub length: Option<u64>,
}

impl LimitWindow {
    /// `None` when `percent` is not a number.
    pub fn new(percent: f64, resets_at: Option<u64>) -> Option<Self> {
        percent.is_finite().then(|| LimitWindow {
            used_percent: percent.round().clamp(0.0, 100.0) as u8,
            resets_at,
            length: None,
        })
    }

    /// This window, `seconds` long.
    pub fn lasting(self, seconds: u64) -> Self {
        LimitWindow {
            length: Some(seconds).filter(|seconds| *seconds > 0),
            ..self
        }
    }
}

/// The 5-hour and the weekly limit. A window the CLI said nothing about is
/// `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLimits {
    pub five_hour: Option<LimitWindow>,
    pub weekly: Option<LimitWindow>,
}

impl UsageLimits {
    pub fn is_empty(&self) -> bool {
        self.five_hour.is_none() && self.weekly.is_none()
    }

    /// These limits, with `newer` in place of the windows it has.
    pub fn updated(self, newer: UsageLimits) -> UsageLimits {
        UsageLimits {
            five_hour: newer.five_hour.or(self.five_hour),
            weekly: newer.weekly.or(self.weekly),
        }
    }
}
