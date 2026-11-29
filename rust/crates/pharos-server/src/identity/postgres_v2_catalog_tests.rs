//! Fixed v1/v2 snapshot boundary; real PostgreSQL validation remains separate.
use super::postgres_schema::{EXPECTED_CATALOG_V1, EXPECTED_CATALOG_V2};
use serde_json::Value;

#[test]
fn v2_contract_adds_only_the_member_pair_constraint_and_index() {
    let v1: Value = serde_json::from_str(EXPECTED_CATALOG_V1).unwrap();
    let mut v2: Value = serde_json::from_str(EXPECTED_CATALOG_V2).unwrap();
    for (section, kind) in [("constraints", "u"), ("indexes", "index")] {
        let entries = v2[section].as_array_mut().unwrap();
        let positions: Vec<_> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                entry["table"] == "member" && entry["name"] == "member_organization_user_unique"
            })
            .map(|(i, _)| i)
            .collect();
        assert_eq!(positions.len(), 1);
        let entry = entries.remove(positions[0]);
        if kind == "u" {
            assert_eq!(entry["kind"], "u");
            assert_eq!(
                entry["definition"],
                "UNIQUE (\"organizationId\", \"userId\")"
            );
        } else {
            assert_eq!(
                entry["definition"],
                "CREATE UNIQUE INDEX member_organization_user_unique ON pharos_identity.member USING btree (\"organizationId\", \"userId\")"
            );
        }
    }
    assert_eq!(v1, v2);
}
