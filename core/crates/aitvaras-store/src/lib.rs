//! The SQLite store of one peer (D8, D10).
//!
//! **Threads.** All writes go through one writer thread, which commits
//! several queued writes in one transaction (each in its own savepoint, so
//! one failing write doesn't take the others down). Reads use a small pool
//! of read-only connections in WAL mode, so a long write never blocks a
//! screen. Neither ever runs on the caller's UI thread: async callers use
//! [`Store::write`] and wrap reads in `spawn_blocking`.
//!
//! **Data.**
//! - [`ops`]: the replicated op log and its per-field last-writer-wins
//!   registers (projects, grants, MCP settings).
//! - [`mcp`]: MCP servers, their per-project switches and tool marks
//!   (replicated), and per-turn read roll-ups (owned).
//! - [`memory`]: memories (replicated).
//! - [`settings`]: values of the settings registry (replicated, or this
//!   device's own).
//! - [`accepted`]: the devices this one accepts, from signed records.
//! - [`agent_keys`]: the agents' own SSH keys: who approves, for which servers
//!   (from signed records), and the approvals held here (this device's own).
//! - [`approvals`]: approval cards (owned).
//! - [`activity`]: the append-only activity log with full-text search
//!   (owned).
//! - [`model_servers`]: model servers the user runs (this device's own).
//! - [`web_search`]: the search service set up (this device's own).
//! - [`drafts`]: messages not sent yet (this device's own).
//! - [`subchats`]: which chat stands under which, and what they are still
//!   to be told (this device's own).
//! - [`usage`]: the last usage limits each agent reported (owned).
//! - [`replication`]: what a peer sends another so op logs converge.
//! - [`backup`]: a copy before each migration, restored if one fails.
//!
//! **Changes.** After every commit the writer broadcasts what changed
//! ([`Change`]), so view models recompute only what they show.

pub mod accepted;
pub mod access;
pub mod accounts;
pub mod activity;
pub mod agent_keys;
pub mod agent_models;
pub mod approvals;
pub mod backends;
pub mod backup;
pub mod chats;
pub mod conversation;
pub mod devices;
pub mod drafts;
mod error;
pub mod find;
pub mod history;
pub mod links;
pub mod mcp;
pub mod memory;
mod migrate;
pub mod mirrors;
pub mod model_servers;
pub mod moves;
pub mod ops;
pub mod project_code;
pub mod proposals;
pub mod replication;
pub mod repositories;
pub mod restricted;
pub mod servers;
pub mod settings;
mod store;
pub mod subchats;
pub mod turns;
pub mod usage;
pub mod web_search;
pub mod workers;
pub mod worktrees;
mod writer;

pub use error::StoreError;
pub use migrate::{MIGRATIONS, SCHEMA_VERSION, migrate_to};
pub use store::{Change, SharedClock, Store, StoreConfig, WriteCtx};
