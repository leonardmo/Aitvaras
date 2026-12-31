//! Chats on Pi with the models of the servers the user runs (#509).

use std::sync::Arc;

use aitvaras_agents::launch::{LaunchToken, ModelAccess};
use aitvaras_agents::models::safe_value;
use aitvaras_agents::{LaunchModel, ModelInfo};
use aitvaras_models::{Coding, MIN_CODING_TOKENS, Model, ModelServers, Priority, Wanted};
use async_trait::async_trait;
use uuid::Uuid;

use crate::launcher::{LocalModels, Offer};

/// The models of this device's list of servers.
#[derive(Clone, Debug)]
pub struct ServerModels(pub Arc<ModelServers>);

/// What a chat stores as its model: which server has it, and its name
/// there. Two servers can have a model of one name.
pub fn model_choice(server: Uuid, model: &str) -> String {
    format!("{server}/{model}")
}

/// Whether a chat can be on this model of this server, and why not, in a few
/// words for its row.
pub fn unusable(server: Uuid, model: &Model) -> Option<&'static str> {
    match model.coding() {
        Coding::NoTools => Some("No tools"),
        Coding::TooSmall => Some("Context too small"),
        // Loading it tells nothing: it runs elsewhere, or was loaded already.
        Coding::Unknown if model.elsewhere() || model.silent => Some("Size unknown"),
        Coding::Yes | Coding::WhenRunning | Coding::Unknown => {
            // A chat's launch passes it on as an argument.
            (!safe_value(&model_choice(server, &model.id))).then_some("Name not supported")
        }
    }
}

/// Below its name in the list: why no chat can run on it, or that its size
/// isn't known, and what to do about it.
pub fn note(server: Uuid, model: &Model) -> Option<String> {
    let k = |tokens: u64| {
        if tokens.is_multiple_of(1024) {
            format!("{}k", tokens / 1024)
        } else {
            format!("{}k", tokens.div_ceil(1000))
        }
    };
    let needs = k(MIN_CODING_TOKENS);
    let why = unusable(server, model);
    Some(match model.coding() {
        Coding::NoTools => "Can't use tools, which a chat needs. Pick another model".into(),
        Coding::TooSmall => match (model.context_tokens, model.max_context_tokens) {
            (_, Some(most)) if most < MIN_CODING_TOKENS => {
                format!(
                    "Has {} of context, a chat needs {needs}. Pick another model",
                    k(most)
                )
            }
            (has, _) => format!(
                "Runs with {} of context, a chat needs {needs}. Give it more in its server",
                k(has.unwrap_or_default())
            ),
        },
        Coding::Unknown if why.is_none() => "Couldn't read its size. Load and check".into(),
        Coding::Unknown if model.elsewhere() || model.silent => {
            "Couldn't read its size. Pick another model".into()
        }
        _ => {
            why?;
            "Its name has characters that can't be used. Rename it in its server".into()
        }
    })
}

pub fn chosen(choice: &str) -> Option<(Uuid, &str)> {
    let (server, model) = choice.split_once('/')?;
    Some((Uuid::parse_str(server).ok()?, model))
}

impl ServerModels {
    async fn known_offer(&self, choice: &str) -> Offer {
        let Some((id, name)) = chosen(choice) else {
            return Offer::Gone(format!("{choice} isn't a model of a server here."));
        };
        let Ok(servers) = self.0.list().await else {
            return Offer::Unknown;
        };
        let Some(listed) = servers.into_iter().find(|listed| listed.server.id == id) else {
            return Offer::Gone(format!("The server of {name} was removed."));
        };
        let server = &listed.server.name;
        let Some(Ok(found)) = listed.state.as_ref().map(|state| &state.found) else {
            return Offer::Unknown;
        };
        let Some(model) = found.models.iter().find(|model| model.id == name) else {
            return Offer::Gone(format!("{server} doesn't have {name} any more."));
        };
        match unusable(id, model) {
            Some(why) => Offer::Gone(format!("{name} can't run a chat: {}.", why.to_lowercase())),
            None => Offer::Here,
        }
    }
}

#[async_trait]
impl LocalModels for ServerModels {
    async fn counts_as_local(&self, model: &str) -> Option<bool> {
        match chosen(model) {
            Some((server, model)) => self.0.counts_as_local(server, model).await,
            None => Some(false),
        }
    }

    async fn list(&self) -> Vec<ModelInfo> {
        let mut models = Vec::new();
        // The default is one that already runs here, else the first here,
        // and one whose size is known before one that has to be tried.
        let mut default: Option<((bool, bool), usize)> = None;
        for listed in self.0.list().await.unwrap_or_default() {
            let trust = listed.trust();
            let Some(Ok(found)) = listed.state.as_ref().map(|state| &state.found) else {
                continue;
            };
            for model in &found.models {
                if unusable(listed.server.id, model).is_some() {
                    continue;
                }
                let known = model.coding() != Coding::Unknown;
                let rank = (known, model.running == Some(true));
                if trust.is_some_and(|trust| trust.is_local(found.kind, model))
                    && default.is_none_or(|(best, _)| rank > best)
                {
                    default = Some((rank, models.len()));
                }
                models.push(ModelInfo {
                    id: model_choice(listed.server.id, &model.id),
                    aliases: Vec::new(),
                    name: model.id.clone(),
                    description: listed.server.name.clone(),
                    efforts: Vec::new(),
                    default_effort: None,
                    default: false,
                    more: false,
                });
            }
        }
        if let Some((_, index)) = default {
            models[index].default = true;
        }
        models
    }

    async fn refresh(&self) {
        let _ = self.0.refresh(false).await;
    }

    async fn offer(&self, model: &str) -> Offer {
        let offer = self.known_offer(model).await;
        if !matches!(offer, Offer::Gone(_)) {
            return offer;
        }
        // Nobody may have looked for a while: a model can be back since.
        self.refresh().await;
        self.known_offer(model).await
    }

    async fn is_cloud(&self, model: &str) -> bool {
        let Some((id, name)) = chosen(model) else {
            return false;
        };
        let servers = self.0.list().await.unwrap_or_default();
        let Some(listed) = servers.into_iter().find(|listed| listed.server.id == id) else {
            return false;
        };
        let (Some(trust), Some(Ok(found))) = (
            listed.trust(),
            listed.state.as_ref().map(|state| &state.found),
        ) else {
            return false;
        };
        let mut models = found.models.iter();
        models.any(|model| model.id == name && !trust.is_local(found.kind, model))
    }

    async fn access(&self, model: &str) -> Result<(ModelAccess, LaunchModel), String> {
        let (server, model) = chosen(model).ok_or("Choose a model for this chat first.")?;
        let route = self.0.route(Wanted {
            server,
            model: model.to_owned(),
            min_context_tokens: MIN_CODING_TOKENS,
            priority: Priority::Chat,
        });
        let route = route.await.map_err(|error| error.to_string())?;
        let access = ModelAccess {
            token: LaunchToken::new(route.token()),
            model: route.model().to_owned(),
            context_tokens: route.context_tokens(),
            images: route.images(),
            tools: route.tools(),
            local: route.local(),
        };
        Ok((access, LaunchModel(Arc::new(route))))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use aitvaras_model::RandomIds;
    use aitvaras_model::model_server::ServerAddress;
    use aitvaras_models::SystemNetwork;
    use aitvaras_store::{Store, StoreConfig, model_servers};
    use aitvaras_testkit::ManualClock;
    use aitvaras_testkit::model_server::{
        FakeModelServer, ollama_model, ollama_model_without_size,
    };
    use serde_json::json;

    /// Two servers have a model of one name: the chat's choice says which
    /// is meant, and a choice that names none starts nothing.
    #[tokio::test]
    async fn a_chat_gets_the_model_of_the_server_it_chose() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(StoreConfig {
            path: dir.path().join("core.sqlite"),
            clock: ManualClock::new(),
            ids: Arc::new(RandomIds),
            readers: 1,
        })
        .unwrap();
        let mut servers = Vec::new();
        for context in [40_000, 50_000] {
            let server = FakeModelServer::start().await;
            server.ollama(
                &json!([ollama_model("hf.co/org/small:4b", 262_144)]),
                &json!([{"name": "hf.co/org/small:4b", "context_length": context}]),
            );
            let address = ServerAddress::parse(&server.address()).unwrap();
            let added = store.write(move |ctx| model_servers::add(ctx, "", &address));
            servers.push((added.await.unwrap().id, context, server));
        }
        let models = ServerModels(ModelServers::new(store, Arc::new(SystemNetwork)));
        let mut tokens = Vec::new();
        for (id, context, _) in &servers {
            let choice = model_choice(*id, "hf.co/org/small:4b");
            assert!(aitvaras_agents::models::safe_value(&choice), "{choice}");
            let (access, _) = models.access(&choice).await.unwrap();
            assert_eq!(access.model, "hf.co/org/small:4b");
            assert!(access.local && models.counts_as_local(&choice).await == Some(true));
            assert_eq!(access.context_tokens, *context);
            assert!(access.tools && !access.images);
            tokens.push(access.token.expose().to_owned());
        }
        assert!(tokens[0].len() >= 32 && tokens[0] != tokens[1]);
        let gone = model_choice(Uuid::nil(), "hf.co/org/small:4b");
        for wrong in ["", "hf.co/org/small:4b", "small", &gone] {
            assert!(models.access(wrong).await.is_err(), "{wrong:?}");
            let local = models.counts_as_local(wrong).await;
            assert_eq!(local, Some(false), "{wrong:?}");
        }
        // Its server is gone for now: that isn't a cloud model.
        let (id, _, server) = servers.remove(0);
        drop(server);
        let choice = model_choice(id, "hf.co/org/small:4b");
        assert_eq!(models.counts_as_local(&choice).await, None);
    }

    /// A model that its server runs elsewhere is a cloud model, and the
    /// launch that gets it says so.
    #[tokio::test]
    async fn a_cloud_model_on_a_local_server_never_counts_as_local() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(StoreConfig {
            path: dir.path().join("test.sqlite"),
            clock: ManualClock::new(),
            ids: Arc::new(RandomIds),
            readers: 1,
        })
        .unwrap();
        let server = FakeModelServer::start().await;
        server.ollama(&json!([ollama_model("big:cloud", 262_144)]), &json!([]));
        let address = ServerAddress::parse(&server.address()).unwrap();
        let added = store.write(move |ctx| model_servers::add(ctx, "", &address));
        let choice = model_choice(added.await.unwrap().id, "big:cloud");
        let models = ServerModels(ModelServers::new(store, Arc::new(SystemNetwork)));
        let (access, _) = models.access(&choice).await.unwrap();
        assert!(!access.local);
        assert_eq!(models.counts_as_local(&choice).await, Some(false));
    }

    #[test]
    fn a_row_says_why_and_what_to_do() {
        let model = |id: &str, has, most, tools| Model {
            id: id.into(),
            context_tokens: has,
            max_context_tokens: most,
            images: None,
            tools,
            running: None,
            remote: false,
            silent: false,
        };
        let says = |model: Model| note(Uuid::nil(), &model).unwrap_or_default();
        assert_eq!(says(model("a", None, Some(262_144), None)), "");
        let rows = [
            (
                model("a", None, None, None),
                "Couldn't read its size. Load and check",
            ),
            (
                model("a:cloud", None, None, None),
                "Couldn't read its size. Pick another model",
            ),
            (
                Model {
                    silent: true,
                    ..model("a", None, None, None)
                },
                "Couldn't read its size. Pick another model",
            ),
            (
                model("a", Some(4_096), Some(262_144), None),
                "Runs with 4k of context, a chat needs 32k. Give it more in its server",
            ),
            (
                model("a", None, Some(8_192), None),
                "Has 8k of context, a chat needs 32k. Pick another model",
            ),
            (
                model("a", None, None, Some(false)),
                "Can't use tools, which a chat needs. Pick another model",
            ),
            (
                model("a b", None, None, None),
                "Its name has characters that can't be used. Rename it in its server",
            ),
        ];
        for (model, expected) in rows {
            assert_eq!(says(model), expected);
        }
    }

    /// Nobody's prompt goes to the cloud because a list happened to begin
    /// with such a model, and what can't run a chat isn't offered.
    #[tokio::test]
    async fn only_a_model_that_counts_as_local_is_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(StoreConfig {
            path: dir.path().join("core.sqlite"),
            clock: ManualClock::new(),
            ids: Arc::new(RandomIds),
            readers: 1,
        })
        .unwrap();
        let server = FakeModelServer::start().await;
        let cloud = ollama_model("big:cloud", 262_144);
        server.ollama(&json!([cloud]), &json!([]));
        let address = ServerAddress::parse(&server.address()).unwrap();
        let added = store.write(move |ctx| model_servers::add(ctx, "", &address));
        let id = added.await.unwrap().id;
        let models = ServerModels(ModelServers::new(store, Arc::new(SystemNetwork)));
        assert!(models.list().await.is_empty(), "not asked yet");
        assert_eq!(models.offer(&model_choice(id, "x")).await, Offer::Unknown);
        let sizeless = |name| ollama_model_without_size(name, name);
        server.ollama(&json!([sizeless("unsized:4b")]), &json!([]));
        models.0.refresh(true).await.unwrap();
        let choice = model_choice(id, "unsized:4b");
        assert_eq!(models.offer(&choice).await, Offer::Here, "it can be tried");
        server.ollama(&json!([cloud]), &json!([]));
        let listed = async || {
            models.0.refresh(true).await.unwrap();
            let list = models.list().await;
            let names: Vec<String> = list.iter().map(|m| m.name.clone()).collect();
            let default = list.into_iter().find(|m| m.default).map(|m| m.name);
            (names, default)
        };
        assert_eq!(listed().await, (vec!["big:cloud".to_owned()], None));
        server.ollama(
            &json!([
                cloud,
                ollama_model("tiny:1b", 2_048),
                sizeless("unsized:4b"),
                sizeless("far:cloud"),
                ollama_model("odd name", 262_144),
                ollama_model("cold:4b", 262_144),
                ollama_model("warm:4b", 262_144),
            ]),
            &json!([{"name": "warm:4b", "context_length": 32_768}]),
        );
        let (names, default) = listed().await;
        assert_eq!(names, ["big:cloud", "unsized:4b", "cold:4b", "warm:4b"]);
        assert_eq!(default.as_deref(), Some("warm:4b"));
        let offers = [
            ("warm:4b", true),
            ("unsized:4b", true),
            ("far:cloud", false),
            ("tiny:1b", false),
            ("odd name", false),
        ];
        for (name, here) in offers {
            let offer = models.offer(&model_choice(id, name)).await;
            assert_eq!(offer == Offer::Here, here, "{name}: {offer:?}");
        }
    }
}
