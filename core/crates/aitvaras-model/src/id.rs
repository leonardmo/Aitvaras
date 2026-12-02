//! Identifiers (D10): UUIDv7 everywhere, one newtype per kind so a card ID
//! can't be passed where a project ID is expected.
//!
//! UUIDv7 sorts by creation time, which keeps database indexes append-mostly.
//! IDs come from an [`IdSource`], so tests use deterministic IDs
//! (`aitvaras-testkit`).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Produces new UUIDs. Production uses [`RandomIds`]; tests use a
/// deterministic source so snapshots stay stable.
pub trait IdSource: Send + Sync + fmt::Debug {
    fn new_uuid(&self) -> Uuid;
}

/// UUIDv7 from the system clock and a random tail.
#[derive(Clone, Copy, Debug, Default)]
pub struct RandomIds;

impl IdSource for RandomIds {
    fn new_uuid(&self) -> Uuid {
        Uuid::now_v7()
    }
}

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn new(ids: &dyn IdSource) -> Self {
                Self(ids.new_uuid())
            }

            /// The 16 bytes as stored in the database.
            pub fn as_bytes(&self) -> &[u8; 16] {
                self.0.as_bytes()
            }

            pub fn from_slice(bytes: &[u8]) -> Option<Self> {
                Uuid::from_slice(bytes).ok().map(Self)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.hyphenated().fmt(f)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(s).map(Self)
            }
        }
    };
}

id_type!(
    /// A project (replicated).
    ProjectId
);
id_type!(
    /// A chat.
    ChatId
);

impl ProjectId {
    /// The built-in General project (D2): the same ID on every device, so
    /// the copies made on each device merge into one.
    pub const GENERAL: ProjectId =
        ProjectId(Uuid::from_u128(0x0000_0000_0000_7000_8000_6765_6e65_7261));
}
id_type!(
    /// An approval card.
    CardId
);
id_type!(
    /// An activity log entry.
    ActivityId
);
id_type!(
    /// One tool invocation, from the call to its outcome.
    InvocationId
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_through_text_and_bytes() {
        let id = ProjectId::new(&RandomIds);
        assert_eq!(id.to_string().parse::<ProjectId>().ok(), Some(id));
        assert_eq!(ProjectId::from_slice(id.as_bytes()), Some(id));
        assert_eq!(id.0.get_version_num(), 7);
    }

    #[test]
    fn bogus_text_is_rejected() {
        assert!("not-an-id".parse::<CardId>().is_err());
        assert!(CardId::from_slice(&[1, 2, 3]).is_none());
    }
}
