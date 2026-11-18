//! Core client interoperability probe. Run only against the owned synthetic
//! gateway supplied by internal/tests/magpie_quota_interop_test.go.
//! No vendor credentials, hardware sampling or UI is involved.
use pharos_http::magpie::MagpieQuotaClient;
use serde_json::json;

#[tokio::main]
async fn main() {
    let origin = std::env::var("PHAROS_MAGPIE_URL").expect("owned test gateway URL");
    let token = std::env::var("PHAROS_MAGPIE_TOKEN").expect("owned test gateway credential");
    let evidence = std::env::var("PHAROS_MAGPIE_EVIDENCE").expect("evidence output path");
    let client = MagpieQuotaClient::new(&origin, Some(&token)).expect("owned local gateway");
    let initial = client.read(false).await;
    assert!(
        initial.iter().all(|p| p.quota_kind.is_none()),
        "a passive read fetched an account before any reading"
    );
    let fresh = client.read(true).await;
    let account = fresh
        .iter()
        .find(|p| p.provider.as_deref() == Some("pharos-fixture-balance"))
        .expect("actual Magpie gateway must return the synthetic provider");
    assert_eq!(account.balance.as_deref(), Some("$12.00"));
    assert_eq!(account.quota_kind.as_deref(), Some("balance"));
    let observation = account.observation.as_ref().expect("source observation");
    assert!(
        observation.sampled_at.is_some(),
        "account source supplied no sample time"
    );
    assert_ne!(observation.status, "unavailable");
    assert_eq!(observation.source, "magpie_account_quota");
    assert!(account.session_count.is_none());
    assert!(account.tokens_used.is_none());
    let kept = client.read(false).await;
    let same = kept
        .iter()
        .find(|p| p.id == account.id)
        .expect("kept account identity");
    assert_eq!(same.balance, account.balance);
    assert_eq!(
        same.observation.as_ref().unwrap().sampled_at,
        observation.sampled_at
    );
    let report = json!({
        "scope":"actual Pharos quota client to pinned Magpie gateway, synthetic vendor; no live account/physical host acceptance",
        "checks":{"initialPassiveReadHadNoAccount":true,"normalRefreshReturnedAccount":true,
            "balanceKindAndUnitsPreserved":true,"sampleTimePreserved":true,
            "keptReadRetainedSample":true,"noFabricatedAccountSessionTotals":true},
        "account":account,"keptAccount":same
    });
    std::fs::write(evidence, serde_json::to_vec_pretty(&report).unwrap()).expect("write evidence");
    println!("Pharos/Magpie quota interop checks passed");
}
