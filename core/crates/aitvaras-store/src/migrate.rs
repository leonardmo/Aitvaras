//! Forward-only migrations. The schema version is SQLite's `user_version`:
//! the number of migrations applied. Migrations already on `main` never
//! change (`make rules` checks the files); new ones are appended.

use rusqlite::Connection;

use crate::error::StoreError;

/// Every migration in order: (name, SQL).
pub const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_initial",
        include_str!("../migrations/0001_initial.sql"),
    ),
    ("0002_chats", include_str!("../migrations/0002_chats.sql")),
    (
        "0003_mcp_settings",
        include_str!("../migrations/0003_mcp_settings.sql"),
    ),
    (
        "0004_sync_quarantine",
        include_str!("../migrations/0004_sync_quarantine.sql"),
    ),
    (
        "0005_activity_retention",
        include_str!("../migrations/0005_activity_retention.sql"),
    ),
    (
        "0006_chat_modes",
        include_str!("../migrations/0006_chat_modes.sql"),
    ),
    (
        "0007_chat_edit_audit",
        include_str!("../migrations/0007_chat_edit_audit.sql"),
    ),
    (
        "0008_chat_moves",
        include_str!("../migrations/0008_chat_moves.sql"),
    ),
    (
        "0009_move_recovery",
        include_str!("../migrations/0009_move_recovery.sql"),
    ),
    (
        "0010_command_warnings",
        include_str!("../migrations/0010_command_warnings.sql"),
    ),
    (
        "0011_chat_mirrors",
        include_str!("../migrations/0011_chat_mirrors.sql"),
    ),
    (
        "0012_chat_worktrees",
        include_str!("../migrations/0012_chat_worktrees.sql"),
    ),
    (
        "0013_chat_turn_flow",
        include_str!("../migrations/0013_chat_turn_flow.sql"),
    ),
    (
        "0014_chat_labels",
        include_str!("../migrations/0014_chat_labels.sql"),
    ),
    ("0015_memory", include_str!("../migrations/0015_memory.sql")),
    (
        "0016_turn_attachments",
        include_str!("../migrations/0016_turn_attachments.sql"),
    ),
    (
        "0017_settings",
        include_str!("../migrations/0017_settings.sql"),
    ),
    (
        "0018_review_block",
        include_str!("../migrations/0018_review_block.sql"),
    ),
    (
        "0019_proposals",
        include_str!("../migrations/0019_proposals.sql"),
    ),
    (
        "0020_project_history",
        include_str!("../migrations/0020_project_history.sql"),
    ),
    (
        "0021_conversations",
        include_str!("../migrations/0021_conversations.sql"),
    ),
    (
        "0022_chat_automation",
        include_str!("../migrations/0022_chat_automation.sql"),
    ),
    (
        "0023_chat_models",
        include_str!("../migrations/0023_chat_models.sql"),
    ),
    (
        "0024_workers",
        include_str!("../migrations/0024_workers.sql"),
    ),
    (
        "0025_accepted_devices",
        include_str!("../migrations/0025_accepted_devices.sql"),
    ),
    (
        "0026_chat_find",
        include_str!("../migrations/0026_chat_find.sql"),
    ),
    (
        "0027_memory_keywords",
        include_str!("../migrations/0027_memory_keywords.sql"),
    ),
    (
        "0028_chat_backends",
        include_str!("../migrations/0028_chat_backends.sql"),
    ),
    (
        "0029_full_access_ends",
        include_str!("../migrations/0029_full_access_ends.sql"),
    ),
    (
        "0030_agent_accounts",
        include_str!("../migrations/0030_agent_accounts.sql"),
    ),
    (
        "0031_device_access",
        include_str!("../migrations/0031_device_access.sql"),
    ),
    (
        "0032_deleted_chat_leftovers",
        include_str!("../migrations/0032_deleted_chat_leftovers.sql"),
    ),
    (
        "0033_undelivered_messages",
        include_str!("../migrations/0033_undelivered_messages.sql"),
    ),
    (
        "0034_repo_server_offers",
        include_str!("../migrations/0034_repo_server_offers.sql"),
    ),
    ("0035_drafts", include_str!("../migrations/0035_drafts.sql")),
    (
        "0036_pi_chats",
        include_str!("../migrations/0036_pi_chats.sql"),
    ),
    (
        "0037_model_servers",
        include_str!("../migrations/0037_model_servers.sql"),
    ),
    (
        "0038_full_access_open",
        include_str!("../migrations/0038_full_access_open.sql"),
    ),
    (
        "0039_draft_picks",
        include_str!("../migrations/0039_draft_picks.sql"),
    ),
    (
        "0040_restricted_chats",
        include_str!("../migrations/0040_restricted_chats.sql"),
    ),
    (
        "0041_into_turn",
        include_str!("../migrations/0041_into_turn.sql"),
    ),
    (
        "0042_subchats",
        include_str!("../migrations/0042_subchats.sql"),
    ),
    (
        "0043_subchat_drafts",
        include_str!("../migrations/0043_subchat_drafts.sql"),
    ),
    (
        "0044_access_asks",
        include_str!("../migrations/0044_access_asks.sql"),
    ),
    (
        "0045_project_code",
        include_str!("../migrations/0045_project_code.sql"),
    ),
    (
        "0046_model_kind",
        include_str!("../migrations/0046_model_kind.sql"),
    ),
    (
        "0047_project_copy",
        include_str!("../migrations/0047_project_copy.sql"),
    ),
    (
        "0048_account_models",
        include_str!("../migrations/0048_account_models.sql"),
    ),
    (
        "0049_agent_limits_seen",
        include_str!("../migrations/0049_agent_limits_seen.sql"),
    ),
    (
        "0050_repositories",
        include_str!("../migrations/0050_repositories.sql"),
    ),
    (
        "0051_github_posts",
        include_str!("../migrations/0051_github_posts.sql"),
    ),
    (
        "0052_worktree_setup",
        include_str!("../migrations/0052_worktree_setup.sql"),
    ),
    (
        "0053_chat_servers",
        include_str!("../migrations/0053_chat_servers.sql"),
    ),
    (
        "0054_history_backlog",
        include_str!("../migrations/0054_history_backlog.sql"),
    ),
    (
        "0055_trigger_limit",
        include_str!("../migrations/0055_trigger_limit.sql"),
    ),
    (
        "0056_device_files",
        include_str!("../migrations/0056_device_files.sql"),
    ),
    (
        "0057_chat_meters",
        include_str!("../migrations/0057_chat_meters.sql"),
    ),
    (
        "0058_undelivered_why",
        include_str!("../migrations/0058_undelivered_why.sql"),
    ),
];

/// The schema version this build creates and understands.
pub const SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

/// Brings the database up to [`SCHEMA_VERSION`], one transaction per
/// migration. Refuses a database written by a newer app.
pub(crate) fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    migrate_to(conn, SCHEMA_VERSION)
}

/// Applies migrations up to `target` (tests build older schemas with it).
pub fn migrate_to(conn: &mut Connection, target: u32) -> Result<(), StoreError> {
    migrate_list(conn, MIGRATIONS, target)
}

/// The schema version of an open database.
pub(crate) fn schema_version(conn: &Connection) -> Result<u32, StoreError> {
    Ok(conn.pragma_query_value(None, "user_version", |row| row.get(0))?)
}

/// [`migrate_to`] over any list of migrations (tests use a list that
/// fails part way).
pub(crate) fn migrate_list(
    conn: &mut Connection,
    migrations: &[(&str, &str)],
    target: u32,
) -> Result<(), StoreError> {
    let known = migrations.len() as u32;
    let current = schema_version(conn)?;
    if current > known {
        return Err(StoreError::NewerSchema {
            found: current,
            known,
        });
    }
    for (index, (name, sql)) in migrations.iter().enumerate() {
        let version = index as u32 + 1;
        if version <= current || version > target {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        if *name == "0027_memory_keywords" {
            crate::memory::backfill_keywords(&tx)?;
        }
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
    }
    Ok(())
}
