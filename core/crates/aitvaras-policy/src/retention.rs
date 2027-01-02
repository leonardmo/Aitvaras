use std::sync::{Arc, OnceLock};

use aitvaras_model::{
    CardId, InvocationId, Mode, Provenance, Risk, Tool, ToolDefinition, ToolError, ToolOutput,
};
use aitvaras_store::{Store, StoreError, activity};
use async_trait::async_trait;
use serde_json::{Value, json};

use crate::{CallResult, Engine, PolicyError, ToolCall};

impl Engine {
    /// A one-shot local Settings tool. Each request requires its own
    /// approval card, including if another request used the same age. The
    /// card says that the entries are on `place`; `asked` is who asked for
    /// it, if not the user on this device.
    pub async fn clear_activity(
        &self,
        days: u32,
        place: &str,
        asked: Option<String>,
        on_approval: impl FnOnce(CardId, String) + Send + 'static,
    ) -> Result<Option<u64>, PolicyError> {
        if days == 0 {
            return Err(StoreError::Invalid("Choose an age of at least one day.".into()).into());
        }
        let invocation = InvocationId::new(self.store.ids().as_ref());
        let provenance = Provenance {
            input: asked,
            ..Provenance::default()
        };
        let tool = Arc::new(ClearActivity {
            place: place.to_owned(),
            provenance: provenance.clone(),
            store: self.store.clone(),
            days,
            invocation,
            removed: OnceLock::new(),
            definition: ToolDefinition {
                name: "activity.clear".into(),
                title: "Clear older activity entries?".into(),
                description: "Permanently remove old activity entries on this device.".into(),
                risk: Risk::Confirmable,
                input_schema: json!({"properties": {"days": {"type": "integer"}}}),
                annotations: None,
                always_asks: true,
            },
        });
        let result = self
            .invoke_tool_with_approval(
                invocation,
                tool.clone(),
                ToolCall {
                    tool: tool.definition.name.clone(),
                    input: json!({"days": days}),
                    project: None,
                    provenance,
                    chat_mode: false,
                    mode: Mode::Ask,
                },
                Some(Box::new(on_approval)),
            )
            .await?;
        match result {
            CallResult::Succeeded(_) => Ok(tool.removed.get().copied()),
            CallResult::Denied { .. } | CallResult::Cancelled => Ok(None),
            CallResult::Failed(message) => Err(PolicyError::ToolFailed(message)),
        }
    }
}

#[derive(Debug)]
struct ClearActivity {
    store: Store,
    place: String,
    days: u32,
    provenance: Provenance,
    invocation: InvocationId,
    removed: OnceLock<u64>,
    definition: ToolDefinition,
}

#[async_trait]
impl Tool for ClearActivity {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _: &Value) -> String {
        let age = if self.days == 1 {
            "1 day".into()
        } else {
            format!("{} days", self.days)
        };
        format!(
            "Permanently remove activity entries on {} that are more than {age} old.",
            self.place
        )
    }

    async fn run(&self, _: Value) -> Result<ToolOutput, ToolError> {
        let (days, invocation) = (self.days, self.invocation);
        let provenance = Provenance {
            device: Some(self.store.device_hex()),
            ..self.provenance.clone()
        };
        let removed = self
            .store
            .write(move |ctx| activity::clear_older_than(ctx, days, invocation, provenance))
            .await
            .map_err(|error| ToolError::Failed(error.to_string()))?;
        let _ = self.removed.set(removed);
        // The atomic writer already logged success under this invocation ID.
        Ok(ToolOutput {
            summary: "Activity cleared".into(),
            detail: None,
        })
    }
}
