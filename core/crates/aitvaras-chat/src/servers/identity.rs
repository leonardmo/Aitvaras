//! Whose server it is (D42). A host key nobody confirmed, or another one than
//! before, is a question of its own to the user, in every mode: no reviewer,
//! no grant and no agent answers it, and no yes to anything else comes with
//! it. What the user confirms goes to Aitvaras's own list, not to `ssh`'s: there it
//! would count for every program on the device, and Settings couldn't take it
//! back.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use aitvaras_model::{
    ASK_SERVER_TOOL, ApprovalScope, FixedCall, SERVER_TOOL, Screening, ServerGrant, Tool,
    ToolDefinition, ToolError, ToolOutput, plain_name,
};
use aitvaras_store::servers;
use async_trait::async_trait;
use serde_json::{Value, json};

use super::ssh::{Found, Place, fingerprints, resolve};
use super::{Call, NOTHING_RAN, ask_definition, failed, store_failed};

/// What this device can say about who a server is.
#[derive(Debug)]
pub(super) enum Identity {
    /// It shows a key this device knows, or can't be asked before a sign-in.
    Known(Found),
    /// Its name may be the agent's invention, so nothing went there yet.
    Stranger(Found),
    New {
        found: Found,
        key: String,
        /// A name this device already knows the same key under.
        also: Option<String>,
    },
    Changed {
        found: Found,
        old: BTreeSet<String>,
        key: String,
    },
}

/// Whether the user has to say first that it is their server.
#[derive(Debug)]
pub(super) enum Known {
    Yes(Found),
    Ask(FixedCall),
}

impl Call {
    /// Asks `server` who it is, without signing in. When it isn't the one
    /// this device knows, every yes for it ends here and now.
    pub(super) async fn identify(&self, server: &str) -> Result<Identity, String> {
        let found = self.find(server).await?;
        if found.stranger {
            return Ok(Identity::Stranger(found));
        }
        let connections = &self.shared.connections;
        let mut others = Vec::new();
        let old = if found.place.keys.is_empty() {
            others = self.same_machines(&found).await?;
            let mut keys = connections.ssh().known_by_address(&found).await;
            keys.extend(others.iter().flat_map(|place| place.keys.clone()));
            keys
        } else {
            let doubted = self.shared.doubts(server);
            // Behind another machine, the first question would go there with
            // the user's key.
            let same = if found.direct {
                connections
                    .is_still(server, &found, &found.place.keys)
                    .await?
            } else {
                !doubted
            };
            if same {
                self.shared.trust(server);
                return Ok(Identity::Known(found));
            }
            found.place.keys.clone()
        };
        let key = connections.shown_key(server, &found).await?;
        let shown = BTreeSet::from([key.clone()]);
        if let Some(why) = connections.ssh().refuses(server, &found, &shown) {
            return Err(why);
        }
        if found.place.keys.contains(&key) {
            self.shared.trust(server);
            return Ok(Identity::Known(found));
        }
        if !old.is_empty() && !old.contains(&key) {
            others.push(found.place.clone());
            self.forget(others).await;
            return Ok(Identity::Changed { found, old, key });
        }
        let also = self.name_of(&found, &key)?;
        Ok(Identity::New { found, key, also })
    }

    /// The servers the user said yes to that are the same machine under another
    /// name or address. A changed key can't pass for a new server through them.
    async fn same_machines(&self, found: &Found) -> Result<Vec<Place>, String> {
        let here = super::ssh::addresses(found).await;
        let mut same = Vec::new();
        for place in self.places()? {
            if place.port == found.place.port
                && !here.is_disjoint(&resolve(&place.address, place.port).await)
            {
                same.push(place);
            }
        }
        Ok(same)
    }

    /// The servers the user confirmed or allowed on this device.
    fn places(&self) -> Result<Vec<Place>, String> {
        let grants = self.grants()?;
        Ok(grants
            .into_iter()
            .filter_map(|grant| match grant {
                ServerGrant::Always { place, .. } => serde_json::from_str(&place).ok(),
                ServerGrant::Known { address, keys, .. } => {
                    // As `ssh` writes it: `[address]:port` for another port.
                    let (address, port) = match address
                        .strip_prefix('[')
                        .and_then(|rest| rest.split_once("]:"))
                    {
                        Some((address, port)) => (address.to_owned(), port.parse().ok()?),
                        None => (address, 22),
                    };
                    Some(Place {
                        user: String::new(),
                        address,
                        port,
                        keys,
                        sign_in: Default::default(),
                    })
                }
            })
            .collect())
    }

    fn grants(&self) -> Result<Vec<ServerGrant>, String> {
        let store = &self.shared.store;
        let grants = store.read(|conn| servers::grants(conn, &store.device_hex()));
        let grants = grants.map_err(|error| store_failed(error).to_string())?;
        Ok(grants.into_iter().map(|(_, grant)| grant).collect())
    }

    /// Under which other name this device knows `key`.
    fn name_of(&self, found: &Found, key: &str) -> Result<Option<String>, String> {
        let confirmed = self.grants()?.into_iter().find_map(|grant| match grant {
            ServerGrant::Known { server, keys, .. } if keys.contains(key) => Some(server),
            _ => None,
        });
        let name = confirmed.or_else(|| self.shared.connections.ssh().name_of(found, key));
        Ok(name.and_then(|name| plain_name(&name, 100)))
    }

    /// Takes back every yes for the machines at `places`, in every chat and
    /// project on this device. Its connections close with them.
    pub(super) async fn forget(&self, places: Vec<Place>) {
        let me = self.shared.store.device_hex();
        // If that can't be written, a yes still counts for its own key only.
        let _ = self
            .shared
            .store
            .write(move |ctx| {
                servers::forget(ctx, &me, |area| {
                    serde_json::from_str(&area.place).is_ok_and(|place: Place| {
                        places.iter().any(|gone| gone.same_machine(&place))
                    })
                })
            })
            .await;
    }

    /// The server, or the question whose it is.
    pub(super) fn ask_who(self: &Arc<Self>, server: &str, identity: Identity) -> Known {
        let (kind, found, key, more) = match identity {
            Identity::Known(found) => return Known::Yes(found),
            Identity::Stranger(found) => ("stranger", found, None, json!({})),
            Identity::New { found, key, also } => {
                ("new", found, Some(key), json!({ "also": also }))
            }
            Identity::Changed { found, old, key } => {
                let old = json!({ "old_keys": fingerprints(&old) });
                ("changed", found, Some(key), old)
            }
        };
        let keys: BTreeSet<String> = key.into_iter().collect();
        let mut input = json!({
            "identity": kind,
            "server": server,
            "place": found.place.shown(),
            "keys": fingerprints(&keys),
        });
        if let (Value::Object(input), Value::Object(more)) = (&mut input, more) {
            input.extend(more);
        }
        Known::Ask(FixedCall {
            tool: Arc::new(FixedIdentity {
                call: Arc::clone(self),
                definition: ask_definition(),
                server: server.to_owned(),
                found,
                kind,
                keys,
                shown_to_user: AtomicBool::new(false),
                yes: AtomicBool::new(false),
            }),
            input,
        })
    }
}

/// The question whose server it is, with what it showed.
#[derive(Debug)]
struct FixedIdentity {
    call: Arc<Call>,
    definition: ToolDefinition,
    server: String,
    found: Found,
    kind: &'static str,
    keys: BTreeSet<String>,
    /// The user got to see it, so without an answer it was a no.
    shown_to_user: AtomicBool,
    /// The user's own answer on this card.
    yes: AtomicBool,
}

impl FixedIdentity {
    fn asked(&self) -> BTreeSet<String> {
        BTreeSet::from([format!("identity {}", self.found.known_as)])
    }
}

#[async_trait]
impl Tool for FixedIdentity {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        let (server, place) = (&self.server, self.found.place.shown());
        match self.kind {
            "changed" => format!("Warning: the identity of {server} ({place}) has changed"),
            "new" => format!("Is {server} ({place}) your server?"),
            _ => format!("Contact {server} ({place}) for the first time"),
        }
    }

    fn screen(&self, _input: &Value) -> Screening {
        let screening = self.call.shared.nagged(self.call.chat, &self.asked());
        let shown = matches!(screening, Screening::Usual);
        self.shown_to_user.store(shown, Ordering::SeqCst);
        screening
    }

    /// In every mode, whatever the definition says.
    fn asks_in_full_access(&self) -> bool {
        true
    }

    fn remembers(&self) -> bool {
        false
    }

    fn approved(&self, scope: ApprovalScope) {
        self.yes
            .store(scope == ApprovalScope::Once, Ordering::SeqCst);
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        // Whatever let it run, only the user's click on this card counts.
        if !self.yes.load(Ordering::SeqCst) {
            return Err(failed(format!(
                "{NOTHING_RAN} Only the user can confirm it."
            )));
        }
        let (shared, chat) = (&self.call.shared, self.call.chat);
        if self.kind == "stranger" {
            shared.may_look(chat, &self.found.known_as);
            return Ok(ToolOutput {
                summary: format!(
                    "The user lets Aitvaras contact {}. Call {ASK_SERVER_TOOL} again: it asks them \
                     whether the server is the right one.",
                    self.server
                ),
                detail: None,
            });
        }
        if self.kind == "changed" {
            self.call.forget(vec![self.found.place.clone()]).await;
        }
        let me = shared.store.device_hex();
        let (server, keys) = (self.server.clone(), self.keys.clone());
        let (shown, known_as) = (self.found.place.shown(), self.found.known_as.clone());
        shared
            .store
            .write(move |ctx| servers::know(ctx, &me, &server, &shown, &known_as, &keys))
            .await
            .map_err(store_failed)?;
        shared.trust(&self.server);
        let next = if self.call.full_access() {
            format!("Go on with {SERVER_TOOL}.")
        } else {
            format!("Now ask with {ASK_SERVER_TOOL} again to work there.")
        };
        Ok(ToolOutput {
            summary: format!(
                "The user confirmed that {} is their server. {next}",
                self.server
            ),
            detail: Some(fingerprints(&self.keys).join("\n")),
        })
    }
}

impl Drop for FixedIdentity {
    fn drop(&mut self) {
        if self.shown_to_user.load(Ordering::SeqCst) && !self.yes.load(Ordering::SeqCst) {
            self.call
                .shared
                .turned_down(self.call.chat, vec![self.asked()], true);
        }
    }
}
