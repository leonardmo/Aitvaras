//! Capability tables (D12, #94): every feature has an entry for every agent,
//! every non-native entry has a generic version, and the docs table is
//! generated from the code.

use aitvaras_agents::capability::{self, CapabilityTable, Feature, Generic, Support};
use aitvaras_agents::{claude, codex, pi};

fn tables() -> [CapabilityTable; 3] {
    [claude::CAPABILITIES, codex::CAPABILITIES, pi::CAPABILITIES]
}

#[test]
fn tables_follow_the_rules() {
    for table in tables() {
        assert_eq!(table.violations(), Vec::<String>::new());
    }
}

#[test]
fn every_missing_entry_names_its_generic_version() {
    for table in tables() {
        for feature in Feature::ALL {
            if table.support(feature) == Support::Generic {
                assert!(
                    matches!(feature.generic(), Generic::Version(how) if !how.is_empty()),
                    "{}: {feature:?}",
                    table.agent
                );
            }
        }
    }
}

#[test]
fn the_rules_catch_a_wrong_entry() {
    fn wrong(feature: Feature) -> Support {
        match feature {
            Feature::NativeFork => Support::Unsupported,
            Feature::Effort => Support::Generic,
            Feature::Usage => Support::Native(" "),
            _ => Support::Native("x"),
        }
    }
    let table = CapabilityTable::new("Wrong", wrong);
    assert_eq!(table.violations().len(), 3);
}

#[test]
fn feature_list_is_complete_and_unique() {
    let mut all = Feature::ALL.to_vec();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), Feature::ALL.len());
}

/// docs/features/agent-capabilities.md holds the generated table. Run with
/// `UPDATE_DOCS=1` to rewrite it after changing a table.
#[test]
fn docs_table_matches_the_code() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../docs/features/agent-capabilities.md");
    let doc = std::fs::read_to_string(&path).unwrap_or_default();
    let start = "<!-- capability-table:start -->\n";
    let end = "<!-- capability-table:end -->";
    let table = capability::render_markdown(&tables());
    let (Some(a), Some(b)) = (doc.find(start), doc.find(end)) else {
        panic!("{} needs the capability-table markers", path.display());
    };
    let expected = format!("{}{start}{table}{}", &doc[..a], &doc[b..]);
    if std::env::var_os("UPDATE_DOCS").is_some() {
        std::fs::write(&path, &expected).unwrap();
    } else {
        assert_eq!(
            doc, expected,
            "run `UPDATE_DOCS=1 cargo nextest run -p aitvaras-agents docs_table` to update the docs"
        );
    }
}
