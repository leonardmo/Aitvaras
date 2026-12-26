//! Chats on Pi with the models of the servers the user runs (#509).

use std::sync::Arc;

use aitvaras_agents::LaunchModel;
use aitvaras_agents::launch::{LaunchToken, ModelAccess};
use aitvaras_models::{MIN_CODING_TOKENS, ModelServers, Priority, Wanted};
use async_trait::async_trait;
use uuid::Uuid;

use crate::launcher::LocalModels;

/// The models of this device's list of servers.
#[derive(Clone, Debug)]
pub struct ServerModels(pub Arc<ModelServers>);

/// What a chat stores as its model: which server has it, and its name
/// there. Two servers can have a model of one name.
pub fn model_choice(server: Uuid, model: &str) -> String {
    format!("{server}/{model}")
}

fn chosen(choice: &str) -> Option<(Uuid, &str)> {
    let (server, model) = choice.split_once('/')?;
    Some((Uuid::parse_str(server).ok()?, model))
}

#[async_trait]
impl LocalModels for ServerModels {
    async fn counts_as_local(&self, model: &str) -> Option<bool> {
        match chosen(model) {
            Some((server, model)) => self.0.counts_as_local(server, model).await,
            None => Some(false),
        }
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
    use aitvaras_testkit::model_server::{FakeModelServer, ollama_model};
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
}
