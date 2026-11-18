//! Read-only live interoperability inspection. Both requests use kept=1;
//! nothing asks a vendor, starts a model, or changes gateway/account settings.
//! Evidence omits account names, users, plans, source provider aliases and keys.
use pharos_http::magpie::MagpieQuotaClient;
use serde_json::{Value, json};
use std::{io::Write, path::PathBuf, time::Duration};

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

#[tokio::main]
async fn main() {
    let origin = std::env::var("PHAROS_MAGPIE_URL").expect("explicit loopback origin");
    let token = std::env::var("PHAROS_MAGPIE_TOKEN").ok();
    let output =
        PathBuf::from(std::env::var("PHAROS_MAGPIE_EVIDENCE").expect("new private evidence path"));
    let client = MagpieQuotaClient::new(&origin, token.as_deref()).expect("local quota client");
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let mut request = http.get(format!(
        "{}/v1/magpie/quotas?kept=1",
        origin.trim_end_matches('/')
    ));
    if let Some(token) = &token {
        request = request.bearer_auth(token);
    }
    let mut response = request.send().await.expect("read retained Magpie report");
    assert!(
        response.status().is_success(),
        "Magpie refused retained quota access"
    );
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.expect("bounded cached response") {
        assert!(body.len() + chunk.len() <= 512 * 1024, "response too large");
        body.extend_from_slice(&chunk);
    }
    let source: Value = serde_json::from_slice(&body).expect("Magpie quota JSON");
    assert_eq!(source["object"], "list");
    let source = source["data"].as_array().expect("source account list");
    let rows = client.read(false).await;
    let mut accounts = Vec::new();
    let mut comparisons = 0;
    let mut valid_dated = 0;
    for row in &rows {
        if row.quota_kind.is_none() {
            continue;
        }
        let original = source
            .iter()
            .find(|q| {
                text(q, "from").is_none()
                    && text(q, "provider") == row.provider.as_deref()
                    && text(q, "name") == Some(row.name.as_str())
                    && text(q, "user") == row.account_label.as_deref()
            })
            .expect("owner account matches independent cached response");
        assert!(
            text(original, "plan") == row.plan.as_deref(),
            "plan mapping changed"
        );
        let observation = row.observation.as_ref().expect("source metadata");
        let available = observation.status != "unavailable";
        if available {
            assert!(
                observation.sampled_at.as_deref().is_some_and(|sample| [
                    text(original, "readAt"),
                    text(original, "asOf")
                ]
                .contains(&Some(sample))),
                "sample time did not come from owner"
            );
            assert!(
                text(original, "balance") == row.balance.as_deref(),
                "balance mapping changed"
            );
            valid_dated += 1;
            for window in &row.windows {
                let source_window = original["windows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|w| {
                        text(w, "name") == Some(window.label.as_str())
                            && text(w, "lane") == window.group.as_deref()
                    })
                    .expect("quota window comes from selected owner");
                if let Some(percent) = window.used_percent {
                    assert_eq!(source_window["used"].as_f64(), Some(percent));
                    assert_ne!(source_window["unlimited"], true);
                    assert_ne!(source_window["text"], true);
                    assert!(source_window.get("balance").is_none());
                }
                if let Some(reset) = &window.resets_at {
                    assert_eq!(text(source_window, "resetsAt"), Some(reset.as_str()));
                }
                if let Some(unit) = &window.unit {
                    assert_eq!(text(source_window, "unit"), Some(unit.as_str()));
                }
            }
        } else {
            assert!(row.windows.is_empty() && row.balance.is_none() && row.logged_in.is_none());
        }
        assert!(row.session_count.is_none() && row.tokens_used.is_none());
        comparisons += 1;
        let provider = row
            .provider
            .as_deref()
            .filter(|p| {
                [
                    "codex",
                    "claude",
                    "cursor",
                    "antigravity",
                    "dsh",
                    "opencode",
                    "gemini",
                ]
                .contains(p)
            })
            .unwrap_or("other");
        accounts.push(json!({"accountIdentityHash":row.id,"providerClass":provider,"quotaKind":row.quota_kind,
            "status":row.status,"observation":row.observation,"windowCount":row.windows.len(),
            "hasAccountLabel":row.account_label.is_some(),"hasPlan":row.plan.is_some(),"hasBalance":row.balance.is_some()}));
    }
    let report = json!({"scope":"actual installed Magpie cached response and actual Pharos client; two passive reads, no vendor refresh or model/UI request",
        "sourceAccountCount":source.len(),"localMappedAccountCount":comparisons,"validDatedAccountCount":valid_dated,
        "accounts":accounts,"checks":{"ownerAccountIdentityMatches":(comparisons>0).then_some(true),"planMappingMatches":(comparisons>0).then_some(true),
            "sampleTimesFromOwner":(valid_dated>0).then_some(true),"availableBalanceAndWindowMappingMatches":(valid_dated>0).then_some(true),"unknownFieldsNotZeroOrFalse":(comparisons>0).then_some(true)},
        "credentialMode":if token.is_some(){"configured_gateway_credential"}else{"documented_owning_loopback_client_no_credential"},
        "limitations":["Cached values do not prove a new authenticated vendor request","Live source may change between reads; failed comparisons must be investigated","Physical two-machine transport is separate"]});
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(output)
        .expect("new evidence file")
        .write_all(&serde_json::to_vec_pretty(&report).unwrap())
        .unwrap();
    println!(
        "{}",
        json!({"localMappedAccounts":comparisons,"validDatedAccounts":valid_dated,"cachedComparisonsPassed":(comparisons>0).then_some(true)})
    );
}
