//! Exact source-sealed PG18 catalog measurements; never bypass live catalog validation.
use sha2::{Digest,Sha256};
fn matches(bytes:&[u8],expected:&str)->bool {hex::encode(Sha256::digest(bytes))==expected}
pub(crate) fn business()->bool {initializer() && matches(include_bytes!("schema.sql"),"5393ae9d8ee9ef193bebbcad3eac06fd43e73b6138775e00a7e351637b358dc4") && matches(include_bytes!("catalog.rs"),"15b3c4eb153e59dc1f31c5e97203d556ff65a99d7d9a6d7e4eb420d0325a2a2a") && matches(include_bytes!("catalog_v9-unmeasured.json"),"9695fc19f52c570f139d4f9d028317dda3e96bcd275c18ee01f7dccaf596fd02")}
pub(crate) fn agent()->bool {initializer() && matches(include_bytes!("agent_schema.sql"),"9555143514d229b152ba6e68df0589b4a275da6d05d0a66884a788c5b9ad3a03") && matches(include_bytes!("agent_catalog.rs"),"5211c49df796cbc19696ed32d3ae2fe1ace3cdf83ef483b53041ceacd3009781") && matches(include_bytes!("agent_catalog_v2.json"),"33c67ad4307b8564fe61e7831eb08f8c6c468e43909ce7d7ea8c642263643b56")}
pub(crate) fn directory()->bool {initializer() && matches(include_bytes!("directory_schema.sql"),"544d20b7457b892cbc48aa3b1cc7b1cec83592cf5c0aeb10b44ebc1292753e81")}
pub(crate) fn connections()->bool {initializer() && matches(include_bytes!("connections_schema.sql"),"e9301079facfcfa1b7d5a2df624a11a7372b4725fb1ab5dd4531e023658943e1")}
pub(crate) fn webhooks()->bool {initializer() && matches(include_bytes!("webhooks_schema.sql"),"bf061ffd88c13ef236578fc7895f7bb73b11551342b44db0569d366033dda0cd")}
pub(crate) fn model_keys()->bool {initializer() && matches(include_bytes!("model_keys_schema.sql"),"f1a6298607b2be083304ce67d30ff7b1feaff20c2826457dced8e1afc7c473aa")}
pub(crate) fn projects()->bool {initializer() && matches(include_bytes!("projects_schema.sql"),"e3f0179333962440826fa85e4252401d78b1160269e1363e363134fe71ef8ee7")}
pub(crate) fn generic_agent()->bool {initializer() && matches(include_bytes!("generic_agent_schema.sql"),"dffec3407b8b9727e433843be9e9de57e330a2e27dfec84c755ca8d1a15ad04d") && matches(include_bytes!("generic_agent_catalog_v1.json"),"694ef7d7e2efebfc672b6e2517e6a03a4f2453a863f61bd816edd3ed5c89e21a")}
pub(crate) fn human()->bool {initializer() && matches(include_bytes!("human_schema.sql"),"7194540fd1e11867f4942cb02d282471d300ab3dd1773ec993efd4a147ca3581") && matches(include_bytes!("human_catalog.rs"),"359b1a45d7a10bdcf9c5abf5efa4c0bf1699f6bc379b8e5f44f7ecf9059d79a1") && matches(include_bytes!("human_catalog_v1.json"),"870d97e942afd2498eee7db4ccf6984538dfa55d994e59728a5e168124e3cf14")}
pub(crate) fn generic_human()->bool {initializer() && matches(include_bytes!("generic_human_schema.sql"),"8f0d37f231161cec1370daf4323608e04918b843682f262655e3a3075d8c76ad") && matches(include_bytes!("generic_human_catalog.rs"),"63448f8b62e8fb7968260555882cd9710bbd82eedcff8a1e539f7527694664c8") && matches(include_bytes!("generic_human_catalog_v1.json"),"e38db8d7ab1d9d3d924d3e94f98f882698b84335c94d6bbf317a54815af56660")}
pub(crate) fn superagent()->bool {initializer() && matches(include_bytes!("superagent_schema.sql"),"52941175f3e099cdb5b166f9803e40a134be2e39ef23bfbda97d5fd871d30bc7") && matches(include_bytes!("superagent_catalog.rs"),"8f596d344251a601b0a793c312cd44ed843cb16816659ab01886ef31d963152e") && matches(include_bytes!("superagent_catalog_v6.json"),"4b015adeedf47ca98047fdab283a07f419c67086207e09a51bcacb06bf156634")}
fn initializer()->bool {matches(include_bytes!("../control/initializer.rs"),"316118f64b8e582f31e3c8f8bd312201402e5fbe2cc4af66d36e7d1c69313aad")}
#[cfg(test)] mod tests {use super::*; #[test] fn measured_sources_match_and_drift_fails(){assert!(business()&&agent()&&superagent()&&human()&&generic_human()&&generic_agent()&&projects()&&directory());assert!(!matches(b"changed source","1e517fd078fcb1f9a91dfcdd1aa2861b73f6585fe22802cbc5741a2dbdeaa711"));}}

// Fixed independent Node physical and compiler evidence; never caller-controlled.
const NODE_V2_APPROVED_EVIDENCE_SHA256: Option<&str> = Some("804de8006f17873d7bb2b44297d7f9078ff515060fc02a162f29524336a58803");
pub(crate) fn node()->bool {
    let Some(evidence_sha) = NODE_V2_APPROVED_EVIDENCE_SHA256 else { return false };
    let Ok(receipt) = serde_json::from_slice::<serde_json::Value>(include_bytes!("node_v2_measurement.json")) else { return false };
    let Some(fields) = receipt.as_object() else { return false };
    if fields.len() != 11 || receipt["scope"] != "node-v2-pg18-catalog-acl" || receipt["accepted"] != true
        || receipt["schema_sha256"] != "cd2d6e8cf6225d8dbe5b7333c0e1bc9b135ed5e180ccb571603deb173ba7a42b"
        || receipt["catalog_sha256"] != "f92d60b7c5484c00d3891ea4864606f580a482215035e7fb1e2dbb49716d8fd9"
        || receipt["initializer_sha256"] != "51de9154b13d1f233e2ce87ecead903ada87bd4596e825edbbb4ab86d66af6d0"
        || receipt["postgres_sha256"] != "60ba84acd99c229b098060b40d86df76e4106fcb4bf5fa03d303df8457767018"
        || receipt["physical_proof_sha256"] != "aac1dc328ea69b70106c3ff291827b0603e19dffdbe6b4d4e2b0274ca84f6b7b"
        || receipt["compile_proof_sha256"] != "015726aa030a20b8f9ffd9ec2be183cb5c322f7653c202643ac807084371c7db"
        || receipt["validator_sha256"] != "ab04056f7c90a6506ce6eb3fa90588de5ff34663114972f7d3eb01f6348cbca0"
        || receipt["live_rust_validator"] != true || receipt["rollback_drift"] != true { return false }
    initializer()
        && matches(include_bytes!("../nodes/pg_node/schema.rs"),"cd2d6e8cf6225d8dbe5b7333c0e1bc9b135ed5e180ccb571603deb173ba7a42b")
        && matches(include_bytes!("../nodes/pg_node/catalog.rs"),"f92d60b7c5484c00d3891ea4864606f580a482215035e7fb1e2dbb49716d8fd9")
        && matches(include_bytes!("../nodes/pg_node/postgres.rs"),"60ba84acd99c229b098060b40d86df76e4106fcb4bf5fa03d303df8457767018")
        && matches(include_bytes!("node_v2_measurement.json"), evidence_sha)
}
#[cfg(test)]
mod node_release_tests {
    #[test]
    fn measured_node_release_matches_and_tamper_fails() { assert!(super::node()); assert!(!super::matches(b"modified receipt",super::NODE_V2_APPROVED_EVIDENCE_SHA256.unwrap())); }
}
