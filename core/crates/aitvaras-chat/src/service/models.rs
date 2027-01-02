//! The model and effort each chat runs with (#282). The lists come from
//! the CLIs on this device; a chat stores a concrete model from them.

use aitvaras_agents::models::{ModelInfo, effort_for, newest, safe_value};

use aitvaras_store::agent_models;

use super::*;
use crate::launcher::Offer;

fn unchecked() -> ChatError {
    ChatError::Invalid("Cannot check the models for this subchat.".into())
}

/// Why there is nothing to pick although the CLI answered, as the end of the
/// sentence on the device's page.
const NO_MODELS: &str = "the CLI named none";

/// Where a chat's model stands against the CLI's current list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelState {
    /// Runs with a model from the list (or the CLI's default where the
    /// CLI lists none).
    Ok,
    /// The CLI no longer offers the chat's model: Send waits until the
    /// user picks another.
    Retired { model: String },
    /// A local model that can't run any more, and why. The same applies.
    Gone { why: String },
}

/// Checks a choice against the CLI's list and pins it: an empty model
/// takes the CLI's default model, an effort the model doesn't accept
/// falls back to the model's default. With no list, only the CLI's own
/// default (empty) is possible.
pub fn pin_choice(
    kind: AgentKind,
    models: &[ModelInfo],
    model: &str,
    effort: &str,
) -> Result<(String, String), ChatError> {
    for value in [model, effort] {
        if !value.is_empty() && !safe_value(value) {
            return Err(ChatError::Invalid(format!(
                "{value:?} isn't a model or effort."
            )));
        }
    }
    if models.is_empty() {
        if model.is_empty() {
            return Ok((String::new(), String::new()));
        }
        return Err(ChatError::Invalid(format!(
            "{} hasn't listed its models on this device yet, so only its default model can be picked. \
             The device's page says why, under Agents, and tries again.",
            agent_title(kind)
        )));
    }
    let info = if model.is_empty() {
        models
            .iter()
            .find(|info| info.default)
            .or_else(|| models.first())
    } else {
        models.iter().find(|info| info.is(model))
    };
    let Some(info) = info else {
        return Err(ChatError::Invalid(format!(
            "{} on this device doesn't offer {model}.",
            agent_title(kind)
        )));
    };
    let chosen = (!effort.is_empty()).then_some(effort);
    Ok((
        info.id.clone(),
        effort_for(info, chosen).unwrap_or_default(),
    ))
}

/// Like [`pin_choice`], for a remembered or default choice: anything that
/// doesn't fit any more quietly becomes the CLI's default.
pub fn pin_default(
    kind: AgentKind,
    models: &[ModelInfo],
    model: &str,
    effort: &str,
) -> (String, String) {
    pin_choice(kind, models, model, effort)
        .or_else(|_| pin_choice(kind, models, "", effort))
        .unwrap_or_default()
}

/// The model `kind` names in `models` now, when a chat that follows `kind`
/// runs on another one (#637).
pub fn newer<'a>(model: &str, kind: &str, models: &'a [ModelInfo]) -> Option<&'a ModelInfo> {
    if kind.is_empty() || model.is_empty() {
        return None;
    }
    newest(models, kind).filter(|info| info.id != model)
}

/// What `chat`, which follows `kind`, offers to switch to. Nothing while
/// another agent waits for its turn: the chip is about that then.
pub fn newer_for<'a>(
    chat: &aitvaras_store::chats::ChatRecord,
    kind: &str,
    models: &'a [ModelInfo],
) -> Option<&'a ModelInfo> {
    if chat.switch_pending() {
        return None;
    }
    newer(&chat.model, kind, models)
}

/// The state of a chat's stored model against `models`.
pub fn model_state(record: &ChatRecord, models: &[ModelInfo]) -> ModelState {
    if record.model.is_empty() || models.is_empty() || models.iter().any(|m| m.id == record.model) {
        ModelState::Ok
    } else {
        ModelState::Retired {
            model: record.model.clone(),
        }
    }
}

impl ChatService {
    fn local(&self, backend: &Backend) -> Option<Arc<dyn crate::launcher::LocalModels>> {
        (backend.kind == AgentKind::Pi)
            .then(|| self.launcher.local_models())
            .flatten()
    }

    /// Chats on Pi can run here. Elsewhere, as on a phone, a remembered local
    /// model is another device's.
    pub fn runs_local_models(&self) -> bool {
        self.launcher.local_models().is_some()
    }

    /// [`pin_choice`] for `backend`. A local model whose server doesn't
    /// answer now can be chosen too, and its launch says what is wrong.
    pub async fn pin(
        &self,
        backend: &Backend,
        model: &str,
        effort: &str,
    ) -> Result<(String, String), ChatError> {
        let local = self.local(backend).filter(|_| !model.is_empty());
        let Some(local) = local else {
            if let Some(local) = self.local(backend) {
                // What runs, and what counts as local, may have changed.
                local.refresh().await;
            }
            let models = self.agent_models(backend.clone()).await?;
            if self.local(backend).is_some() && !models.iter().any(|info| info.default) {
                // Never one in the cloud that nobody picked.
                return Ok((String::new(), String::new()));
            }
            return pin_choice(backend.kind, &models, model, effort);
        };
        if !safe_value(model) {
            return Err(ChatError::Invalid(format!("{model:?} isn't a model.")));
        }
        match local.offer(model).await {
            Offer::Here | Offer::Unknown => Ok((model.to_owned(), String::new())),
            Offer::Gone(why) => Err(ChatError::Invalid(why)),
        }
    }

    /// The models `kind` offers on this device, as last read; empty before
    /// the first read or when the CLI lists none.
    pub async fn agent_models(
        &self,
        backend: impl Into<Backend> + Send,
    ) -> Result<Vec<ModelInfo>, ChatError> {
        let backend = backend.into();
        if let Some(local) = self.local(&backend) {
            return Ok(local.list().await);
        }
        let name = backend.name();
        let stored = self
            .read(move |store| store.read(|conn| agent_models::get(conn, &name)))
            .await?;
        Ok(stored
            .and_then(|stored| serde_json::from_str(&stored.models).ok())
            .unwrap_or_default())
    }

    /// Reads the CLI's list again when its version changed since the last
    /// read or that failed, or always with `force`. A failed read keeps the last list,
    /// and why it failed.
    pub async fn refresh_models(
        &self,
        backend: impl Into<Backend> + Send,
        force: bool,
    ) -> Result<Vec<ModelInfo>, ChatError> {
        self.read_models(&backend.into(), force, true).await
    }

    /// Before starting a subchat, require an answer from the target
    /// CLI. A cached list can describe a model that was withdrawn.
    pub async fn verify_worker_models(
        &self,
        backend: impl Into<Backend> + Send,
    ) -> Result<(), ChatError> {
        self.read_models(&backend.into(), true, false)
            .await
            .map(|_| ())
    }

    async fn read_models(
        &self,
        backend: &Backend,
        force: bool,
        allow_cached: bool,
    ) -> Result<Vec<ModelInfo>, ChatError> {
        if let Some(local) = self.local(backend) {
            return Ok(local.list().await);
        }
        let _one_at_a_time = self.models_refresh.lock().await;
        let name = backend.name();
        let wanted = name.clone();
        let stored = self
            .read(move |store| store.read(|conn| agent_models::get(conn, &wanted)))
            .await?;
        let version = self.launcher.cli_version(backend.kind).await;
        if !force
            && let (Some(stored), Some(version)) = (&stored, &version)
            && &stored.version == version
            && stored.problem.is_empty()
        {
            return Ok(serde_json::from_str(&stored.models).unwrap_or_default());
        }
        let read = self.launcher.models(backend).await;
        // It answered, but nothing can be picked: worth a reason and another
        // try. A subchat only needs the answer.
        let empty = read.as_ref().is_ok_and(Vec::is_empty);
        let started = stored.clone();
        match read {
            Ok(models) if !empty => {
                let json = serde_json::to_string(&models).map_err(StoreError::from)?;
                let version = version.unwrap_or_default();
                self.store
                    .write(move |ctx| {
                        // Signed in meanwhile: another read follows.
                        if !agent_models::is_from(ctx.conn(), &name, started.as_ref())? {
                            return Ok(());
                        }
                        agent_models::save(ctx, &name, &version, &json)
                    })
                    .await?;
                Ok(models)
            }
            Err(_) if !allow_cached => Err(unchecked()),
            // The last list stays; the chip offers it until a read works.
            // The device's page says why it didn't.
            read => {
                let problem = read.map_or_else(|error| error.to_string(), |_| NO_MODELS.to_owned());
                self.store
                    .write(move |ctx| {
                        if !agent_models::is_from(ctx.conn(), &name, started.as_ref())? {
                            return Ok(());
                        }
                        agent_models::failed(ctx, &name, &problem, version.as_deref())
                    })
                    .await?;
                let list: Vec<ModelInfo> = stored
                    .and_then(|stored| serde_json::from_str(&stored.models).ok())
                    .unwrap_or_default();
                // The last list can name a model that is gone.
                if !allow_cached && !list.is_empty() {
                    return Err(unchecked());
                }
                Ok(list)
            }
        }
    }

    /// Changes the chat's model and effort. They apply from the next turn:
    /// a running turn keeps its model, and the next Send starts the agent
    /// again, resuming its session.
    pub async fn set_model(
        &self,
        chat: ChatId,
        model: &str,
        effort: &str,
    ) -> Result<(), ChatError> {
        let record = self.record(chat).await?;
        if record.status == ChatStatus::Moving {
            return Err(ChatError::Moving);
        }
        let backend = parse_backend(&record.agent)?;
        let (model, effort) = self.pin(&backend, model, effort).await?;
        self.check_restricted(chat, &backend, &model).await?;
        let kind = match record.user_started {
            // Only the effort changes: the chat follows what it followed,
            // also when its CLI names a newer model so by now. The user
            // ends that with Keep, not by touching the effort.
            true if model == record.model => {
                self.read(move |store| store.read(|conn| chats::model_kind(conn, chat)))
                    .await?
            }
            true => self.kind_of(&backend, &model).await,
            false => String::new(),
        };
        let same = record.user_started && model == record.model;
        self.store
            .write(move |ctx| {
                if same {
                    // The model wasn't chosen again, so it isn't what the
                    // project's next chats start with: a chat the user
                    // keeps on a version would make that version theirs.
                    chats::set_model(ctx, chat, &model, &effort, false)?;
                    chats::follow(ctx, chat, &kind, false)?;
                    return chats::remember_effort(ctx, chat);
                }
                chats::set_model(ctx, chat, &model, &effort, true)?;
                chats::follow(ctx, chat, &kind, true)
            })
            .await?;
        Ok(())
    }

    /// The kind a choice of `model` follows on `backend` (#637): the name
    /// its CLI offers it under as the newest of a kind now. Empty: one
    /// version, a local model, or a CLI that listed nothing.
    pub(super) async fn kind_of(&self, backend: &Backend, model: &str) -> String {
        if model.is_empty() || self.local(backend).is_some() {
            return String::new();
        }
        let models = self.agent_models(backend.clone()).await.unwrap_or_default();
        models
            .iter()
            .find(|info| info.id == model)
            .and_then(ModelInfo::kind)
            .unwrap_or_default()
            .to_owned()
    }

    /// What a chat of `agent` that another device moved here runs on: its
    /// model, effort and the kind it follows (#637), as far as this
    /// device's CLI offers them. Not the model, but one of its kind: the
    /// newest of that. Neither, or a local model, which is that device's:
    /// all empty, the CLI's own default.
    pub async fn moved_model(
        &self,
        agent: &str,
        model: &str,
        effort: &str,
        kind: &str,
    ) -> (String, String, String) {
        let none = Default::default();
        let Ok(backend) = parse_backend(agent) else {
            return none;
        };
        if model.is_empty() || self.local(&backend).is_some() {
            return none;
        }
        let models = (self.agent_models(backend.clone()).await).unwrap_or_default();
        let named = newest(&models, kind).filter(|_| !kind.is_empty());
        let Some(info) = (models.iter().find(|info| info.id == model)).or(named) else {
            return none;
        };
        // The effort comes from another device: one it can't be is dropped.
        let (model, effort) = pin_choice(backend.kind, &models, &info.id, effort)
            .or_else(|_| pin_choice(backend.kind, &models, &info.id, ""))
            .unwrap_or_default();
        let kind = named.map(|_| kind.to_owned()).unwrap_or_default();
        (model, effort, kind)
    }

    /// The newer model a chat that follows a kind could switch to: the one
    /// its CLI names so now, when that is no longer the chat's own. `None`
    /// for a chat on one version, while another agent waits for its turn,
    /// and where the CLI's list doesn't have it.
    pub async fn newer_model(&self, chat: ChatId) -> Result<Option<ModelInfo>, ChatError> {
        let record = self.record(chat).await?;
        let kind = self
            .read(move |store| store.read(|conn| chats::model_kind(conn, chat)))
            .await?;
        let backend = parse_backend(&record.agent)?;
        let models = self.agent_models(backend).await?;
        Ok(newer_for(&record, &kind, &models).cloned())
    }

    /// The user keeps the chat on its version: it follows no kind any more,
    /// so nothing newer is offered. What the project remembers stays.
    pub async fn keep_model(&self, chat: ChatId) -> Result<(), ChatError> {
        self.record(chat).await?;
        self.store
            .write(move |ctx| chats::follow(ctx, chat, "", false))
            .await?;
        Ok(())
    }

    /// Gives a chat whose model is retired the CLI's default model, for a
    /// message from a device that didn't know or can't pick one. Not the user's choice, so
    /// the project doesn't remember it.
    pub async fn replace_retired_model(&self, chat: ChatId) -> Result<(), ChatError> {
        let record = self.record(chat).await?;
        let backend = parse_backend(&record.agent)?;
        if self.local(&backend).is_some() {
            // No other local model stands in for it by itself: it may count
            // as cloud, or be much weaker.
            return self.check_model(chat).await;
        }
        let kind = backend.kind;
        let models = self.agent_models(backend.clone()).await?;
        if model_state(&record, &models) == ModelState::Ok {
            return Ok(());
        }
        if !record.user_started
            || self
                .read(move |store| {
                    store.read(|c| {
                        aitvaras_store::subchats::parent(c, chat).map(|parent| parent.is_some())
                    })
                })
                .await?
        {
            return Err(ChatError::Invalid(
                "Choose a replacement model for this subchat before sending.".into(),
            ));
        }
        // The newest of the kind the chat followed, where its CLI still
        // names one (#637); else the CLI's default model.
        let followed = self
            .read(move |store| store.read(|conn| chats::model_kind(conn, chat)))
            .await?;
        let (model, effort, followed) = match newest(&models, &followed) {
            Some(info) if !followed.is_empty() => {
                let (model, effort) = pin_choice(kind, &models, &info.id, &record.effort)?;
                (model, effort, followed)
            }
            _ => {
                let (model, effort) = pin_default(kind, &models, "", &record.effort);
                (model, effort, String::new())
            }
        };
        self.check_restricted(chat, &backend, &model).await?;
        self.store
            .write(move |ctx| {
                chats::set_model(ctx, chat, &model, &effort, false)?;
                chats::follow(ctx, chat, &followed, false)
            })
            .await?;
        Ok(())
    }

    /// Where the chat's model stands against its CLI's list.
    pub async fn model_state(&self, chat: ChatId) -> Result<ModelState, ChatError> {
        let record = self.record(chat).await?;
        let backend = parse_backend(&record.agent)?;
        if let Some(local) = self.local(&backend) {
            if record.model.is_empty() {
                return Ok(ModelState::Ok);
            }
            return Ok(match local.offer(&record.model).await {
                Offer::Here | Offer::Unknown => ModelState::Ok,
                Offer::Gone(why) => ModelState::Gone { why },
            });
        }
        let models = self.agent_models(backend).await?;
        Ok(model_state(&record, &models))
    }

    /// A new chat's model and effort: the user's choice, checked; else the
    /// project's last choice for this agent, else the CLI's default.
    pub(super) async fn new_chat_model(
        &self,
        project: ProjectId,
        backend: &Backend,
        options: &StartOptions,
    ) -> Result<(String, String), ChatError> {
        let effort = options.effort.as_deref().unwrap_or("");
        if let Some(model) = &options.model {
            return self.pin(backend, model, effort).await;
        }
        let defaults = self
            .read(move |store| {
                store.read(|conn| aitvaras_store::settings::new_chat_defaults(conn, project))
            })
            .await?;
        let (model, remembered) = if defaults.agent == backend.name() {
            (defaults.model, defaults.effort)
        } else {
            (String::new(), String::new())
        };
        let effort = options.effort.clone().unwrap_or(remembered);
        if let Some(local) = self.local(backend) {
            local.refresh().await;
            // The last choice isn't the user's word for this chat.
            let model = if local.is_cloud(&model).await {
                String::new()
            } else {
                model
            };
            return match self.pin(backend, &model, &effort).await {
                Ok(pinned) => Ok(pinned),
                Err(_) => self.pin(backend, "", &effort).await,
            };
        }
        let models = self.agent_models(backend.clone()).await?;
        Ok(pin_default(backend.kind, &models, &model, &effort))
    }

    /// Refuses a Send while the chat's model is retired.
    pub(super) async fn check_model(&self, chat: ChatId) -> Result<(), ChatError> {
        match self.model_state(chat).await? {
            ModelState::Ok => Ok(()),
            ModelState::Retired { model } => Err(ChatError::Invalid(format!(
                "{model} is no longer offered. Pick another model to send."
            ))),
            ModelState::Gone { why } => Err(ChatError::Invalid(format!(
                "{why} Pick another model to send."
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, default: bool, efforts: &[&str], default_effort: Option<&str>) -> ModelInfo {
        ModelInfo {
            id: id.into(),
            aliases: Vec::new(),
            name: id.into(),
            description: String::new(),
            efforts: efforts.iter().map(|e| (*e).to_owned()).collect(),
            default_effort: default_effort.map(str::to_owned),
            default,
            more: false,
        }
    }

    fn list() -> Vec<ModelInfo> {
        vec![
            model("big", true, &["low", "high"], Some("high")),
            model("small", false, &[], None),
        ]
    }

    #[test]
    fn an_empty_choice_pins_the_default_model() {
        let pinned = pin_choice(AgentKind::Claude, &list(), "", "").unwrap();
        assert_eq!(pinned, ("big".to_owned(), "high".to_owned()));
    }

    #[test]
    fn effort_follows_the_model() {
        assert_eq!(
            pin_choice(AgentKind::Claude, &list(), "big", "low").unwrap(),
            ("big".to_owned(), "low".to_owned())
        );
        assert_eq!(
            pin_choice(AgentKind::Claude, &list(), "big", "max").unwrap(),
            ("big".to_owned(), "high".to_owned())
        );
        assert_eq!(
            pin_choice(AgentKind::Claude, &list(), "small", "high").unwrap(),
            ("small".to_owned(), String::new())
        );
    }

    #[test]
    fn refuses_options_and_models_not_listed() {
        for (model, effort) in [("-big", ""), ("big", "--x"), ("other", ""), ("a b", "")] {
            assert!(
                pin_choice(AgentKind::Codex, &list(), model, effort).is_err(),
                "{model:?} {effort:?}"
            );
        }
    }

    #[test]
    fn without_a_list_only_the_default() {
        assert_eq!(
            pin_choice(AgentKind::Codex, &[], "", "high").unwrap(),
            (String::new(), String::new())
        );
        assert!(pin_choice(AgentKind::Codex, &[], "gpt-x", "").is_err());
        assert_eq!(
            pin_default(AgentKind::Codex, &[], "gpt-x", "high"),
            (String::new(), String::new())
        );
    }

    #[test]
    fn a_remembered_model_that_is_gone_becomes_the_default() {
        assert_eq!(
            pin_default(AgentKind::Claude, &list(), "gone", "low"),
            ("big".to_owned(), "low".to_owned())
        );
    }
}
