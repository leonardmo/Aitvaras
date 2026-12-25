//! Which models count as local. Local-only mode and sensitive memories go by
//! it (D4, D20), so everything that isn't known to be local counts as cloud.

use crate::place::Place;
use crate::probe::{Model, ServerKind};

/// The smallest usable context for a coding chat, in tokens.
pub const MIN_CODING_TOKENS: u64 = 32_000;

/// What vouches for a server where it is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    /// On this device's loopback. A server that says itself where its models
    /// run needs nobody's word.
    ThisDevice,
    /// The user said that it is their own machine, and it is where it was
    /// then.
    Confirmed,
    /// In a private network, and the user didn't say.
    Unconfirmed,
    /// The user's word was for another place, or this one can't be told
    /// from others.
    Elsewhere,
    /// On the internet. The user's word doesn't change that.
    Public,
}

impl Trust {
    pub fn of(place: &Place, confirmed: Option<&str>) -> Trust {
        if *place == Place::Public {
            return Trust::Public;
        }
        match confirmed {
            Some(confirmed) if place.key() == Some(confirmed) => Trust::Confirmed,
            _ if *place == Place::Loopback => Trust::ThisDevice,
            Some(_) => Trust::Elsewhere,
            None => Trust::Unconfirmed,
        }
    }

    /// Whether the user's word would make a difference.
    pub fn confirmable(self, kind: ServerKind) -> bool {
        match self {
            Trust::ThisDevice => !kind.says_where(),
            Trust::Unconfirmed | Trust::Elsewhere => true,
            Trust::Confirmed | Trust::Public => false,
        }
    }

    /// Whether a model of a server of this kind counts as local.
    pub fn is_local(self, kind: ServerKind, model: &Model) -> bool {
        if model.remote || named_cloud(&model.id) {
            return false;
        }
        match self {
            Trust::Confirmed => true,
            Trust::ThisDevice => kind.says_where(),
            Trust::Unconfirmed | Trust::Elsewhere | Trust::Public => false,
        }
    }
}

/// Ollama's names for models in its cloud: `name:cloud`, `name:31b-cloud`
/// and `name-cloud`. Any server may pass such a name on to an Ollama.
pub fn named_cloud(id: &str) -> bool {
    id.to_lowercase()
        .split(['/', ':', '@'])
        .map(str::trim)
        .any(|part| part == "cloud" || part.ends_with("-cloud"))
}

/// Whether a coding chat can use a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coding {
    Yes,
    /// Its context is known only once it runs, and could be enough.
    WhenRunning,
    /// Less than [`MIN_CODING_TOKENS`].
    TooSmall,
    /// It can't call tools.
    NoTools,
    /// The server doesn't say how much context it has.
    Unknown,
}

impl Model {
    pub fn coding(&self) -> Coding {
        if self.tools == Some(false) {
            return Coding::NoTools;
        }
        match (self.context_tokens, self.max_context_tokens) {
            (Some(usable), _) if usable >= MIN_CODING_TOKENS => Coding::Yes,
            (Some(_), _) => Coding::TooSmall,
            (None, Some(max)) if max < MIN_CODING_TOKENS => Coding::TooSmall,
            (None, Some(_)) => Coding::WhenRunning,
            (None, None) => Coding::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str) -> Model {
        Model {
            id: id.into(),
            context_tokens: None,
            max_context_tokens: None,
            images: None,
            tools: None,
            running: None,
            remote: false,
        }
    }

    #[test]
    fn a_model_is_cloud_unless_something_vouches_for_it() {
        use ServerKind::{LlamaCpp, LmStudio, Ollama, Other};
        let here = Trust::of(&Place::Loopback, None);
        for (kind, local) in [
            (Ollama, true),
            (LlamaCpp, true),
            (LmStudio, false),
            (Other, false),
        ] {
            assert_eq!(here.is_local(kind, &model("x:4b")), local, "{kind:?}");
            assert_eq!(here.confirmable(kind), !local, "{kind:?}");
        }
        let confirmed = Trust::of(&Place::Loopback, Some("loopback"));
        assert!(confirmed.is_local(LmStudio, &model("x")));

        let home = Place::Private(Some("card a".into()));
        assert!(!Trust::of(&home, None).is_local(Ollama, &model("x")));
        assert!(Trust::of(&home, Some("card a")).is_local(Other, &model("x")));
    }

    /// Attack: the same address in another network, or one that can't be
    /// told from it.
    #[test]
    fn the_users_word_stays_with_the_network_it_was_for() {
        for elsewhere in [Place::Private(Some("card b".into())), Place::Private(None)] {
            let trust = Trust::of(&elsewhere, Some("card a"));
            assert_eq!(trust, Trust::Elsewhere);
            assert!(!trust.is_local(ServerKind::Ollama, &model("x")));
        }
        // A name that led to the network and now leads here is this device.
        let here = Trust::of(&Place::Loopback, Some("card a"));
        assert!(!here.is_local(ServerKind::Other, &model("x")));
        let public = Trust::of(&Place::Public, Some("card a"));
        assert_eq!(public, Trust::Public);
        assert!(!public.is_local(ServerKind::Ollama, &model("x")));
        assert!(!public.confirmable(ServerKind::Other));
    }

    #[test]
    fn ollamas_cloud_models_are_cloud_whatever_vouches_for_the_server() {
        for id in [
            "x:cloud",
            "x:31b-cloud",
            "x:31B-Cloud",
            "x-cloud",
            "x-cloud:latest",
            "team/x:cloud",
            "hub.example/team/x:cloud@sha256:0",
        ] {
            assert!(named_cloud(id), "{id}");
            assert!(!Trust::Confirmed.is_local(ServerKind::Ollama, &model(id)));
            assert!(!Trust::ThisDevice.is_local(ServerKind::Ollama, &model(id)));
        }
        for id in ["qwen3:4b", "cloudy:7b", "x:cloud-1b"] {
            assert!(!named_cloud(id), "{id}");
        }
        let passed_on = Model {
            remote: true,
            ..model("mine:latest")
        };
        assert!(!Trust::Confirmed.is_local(ServerKind::Ollama, &passed_on));
    }

    #[test]
    fn coding_needs_tools_and_a_known_context() {
        let with = |context, max, tools| {
            Model {
                context_tokens: context,
                max_context_tokens: max,
                tools,
                ..model("x")
            }
            .coding()
        };
        assert_eq!(with(Some(32_768), None, None), Coding::Yes);
        // The maximum doesn't help when the server runs it with less.
        assert_eq!(
            with(Some(4_096), Some(262_144), Some(true)),
            Coding::TooSmall
        );
        assert_eq!(with(None, Some(262_144), Some(true)), Coding::WhenRunning);
        assert_eq!(with(None, Some(8_192), None), Coding::TooSmall);
        assert_eq!(with(None, None, None), Coding::Unknown);
        assert_eq!(with(Some(262_144), None, Some(false)), Coding::NoTools);
    }
}
