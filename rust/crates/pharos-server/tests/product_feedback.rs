pub use pharos_server::{Error, Result, TenantRuntime, collaboration, feedback, human_requests};
#[path = "../src/product_feedback.rs"]
mod product_feedback;
#[path = "../src/product_feedback_evidence.rs"]
mod product_feedback_evidence;
use collaboration::{ChatActor, ChatActorKind};
use feedback::{Actor, Authority, Ledger, SecurityClass, Submission, Target};
use human_requests::{Answer, OptionItem, Source, Spec};
use pharos_server::{TenantCatalog, TenantId};
use product_feedback::{Config, Policy};
use sha2::{Digest, Sha256};

struct Allowed(bool);
impl Authority for Allowed {
    fn allowed(&self, _: &str, _: &Actor, _: &str, _: Option<&str>) -> bool {
        self.0
    }
}
impl Policy for Allowed {
    fn reviewer_current(&self, _: &str, _: &str, _: &str, _: &str) -> bool {
        self.0
    }
    fn binding_current(&self, _: &str, _: &str, _: &Config) -> bool {
        self.0
    }
    fn security_binding_current(&self, _: &str, _: &str, _: &Config) -> bool {
        true
    }
    fn return_agent_current(&self, _: &str, _: &str, _: &ChatActor) -> bool {
        self.0
    }
}
fn chat(id: &str, membership: &str) -> ChatActor {
    ChatActor {
        kind: ChatActorKind::User,
        actor_id: id.into(),
        owner_principal_id: id.into(),
        membership_instance: membership.into(),
        session_ref: None,
    }
}
#[test]
fn private_intake_uses_approved_source_and_canonical_task() {
    let root = std::env::temp_dir().join(format!("pharos-pf-{}", uuid::Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&root).unwrap();
    let source = catalog
        .bootstrap(&TenantId::parse("customer").unwrap())
        .unwrap();
    let destination = catalog
        .bootstrap(&TenantId::parse("maintenance").unwrap())
        .unwrap();
    let source_chat = source.initialize_collaboration().unwrap();
    let alice = chat("alice", "m1");
    let source_channel = source_chat
        .create_channel(&alice, "source", "Customer")
        .unwrap()
        .channel_id;
    let source_thread = source_chat
        .create_thread(&alice, "source-thread", &source_channel, "Feedback")
        .unwrap()
        .thread_id;
    let mut ledger = Ledger::initialize(&source).unwrap();
    product_feedback::initialize(&source).unwrap();
    let actor = Actor {
        kind: "user".into(),
        id: "alice".into(),
        owner: "alice".into(),
        membership: "m1".into(),
    };
    let target = Target {
        owner: "fixed".into(),
        repo: "product".into(),
        repository_id: 42,
        revision: "v1".into(),
        review_required: true,
    };
    let input = Submission {
        security_class: SecurityClass::PublicFeedback,
        title: "Fix button".into(),
        body: "Button does not respond".into(),
        source_thread: Some(source_thread.clone()),
        review_thread: Some(source_thread.clone()),
        return_to_thread: true,
    };
    let receipt = ledger
        .submit(
            &Allowed(true),
            &actor,
            &source_channel,
            &target,
            "submit",
            &input,
        )
        .unwrap();
    let payload = ledger.review_payload(&source_channel, &receipt.id).unwrap();
    let reference = Source {
        kind: "feedback".into(),
        id: receipt.id.clone(),
        revision: target.revision.clone(),
        hash: hex::encode(&payload.payload_hash),
    };
    let spec = Spec {
        kind: "approval".into(),
        question: "Review the complete feedback and publication target before deciding.".into(),
        options: vec![
            OptionItem {
                id: "approve".into(),
                label: "Approve".into(),
            },
            OptionItem {
                id: "reject".into(),
                label: "Reject".into(),
            },
        ],
        eligible: "reviewers".into(),
        expires_at: None,
    };
    let req = source
        .create_human_request(
            &alice,
            &source_channel,
            &source_thread,
            &format!(
                "feedback-review-{}-{}",
                receipt.id,
                hex::encode(&payload.payload_hash)
            ),
            &spec,
            &reference,
        )
        .unwrap();
    ledger
        .record_review_view(&receipt.id, &req.id, "alice", "m1", &payload.payload_hash)
        .unwrap();
    let store = destination.initialize_collaboration().unwrap();
    let maintainer = chat("pai", "m");
    let channel = store
        .create_channel(&maintainer, "channel", "Maintenance")
        .unwrap();
    let security_channel = store
        .create_channel(&maintainer, "private-security", "Security")
        .unwrap()
        .channel_id;
    let config = Config {
        maintenance_tenant: "maintenance".into(),
        maintenance_channel: channel.channel_id.clone(),
        security_channel: security_channel.clone(),
        target,
        max_per_day: 4,
        max_bytes_per_day: 1000,
        evidence_files: product_feedback::FixedEvidenceFiles {
            release_receipt: root.join("release-receipt.json"),
            verification_receipt: root.join("verification-receipt.json"),
        },
    };
    let class = Some(req.id.as_str());
    assert!(
        product_feedback::intake(
            &source,
            &ledger,
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &store,
            &maintainer,
            class
        )
        .is_err()
    );
    source
        .decide_human_request(
            &alice,
            &source_channel,
            &req.id,
            req.revision,
            "approve",
            &Answer {
                option_id: Some("approve".into()),
                text: None,
            },
        )
        .unwrap();
    assert!(
        product_feedback::intake(
            &source,
            &ledger,
            &Allowed(false),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &store,
            &maintainer,
            class
        )
        .is_err()
    );
    // This exercises the domain journal only. The host's signed HTTP fixture
    // must separately prove that these records follow actual signature checks.
    ledger
        .begin(
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &config.target,
        )
        .unwrap();
    ledger
        .published(
            &receipt.id,
            &config.target,
            7,
            "https://github.com/fixed/product/issues/7",
            "node",
            true,
        )
        .unwrap();
    assert!(
        product_feedback::intake(
            &source,
            &ledger,
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &store,
            &maintainer,
            class
        )
        .is_err()
    );
    ledger
        .store_verified_event(
            "fixed", "product", 42, 7, "delivery", &[4u8; 32], "issue", "opened",
        )
        .unwrap();
    ledger.link_verified_event(10).unwrap();
    let stale = source
        .create_human_request(
            &alice,
            &source_channel,
            &source_thread,
            &format!("feedback-review-{}", receipt.id),
            &spec,
            &reference,
        )
        .unwrap();
    ledger
        .record_review_view(&receipt.id, &stale.id, "alice", "m1", &payload.payload_hash)
        .unwrap();
    source
        .decide_human_request(
            &alice,
            &source_channel,
            &stale.id,
            stale.revision,
            "approve-stale",
            &Answer {
                option_id: Some("approve".into()),
                text: None,
            },
        )
        .unwrap();
    assert!(
        product_feedback::intake(
            &source,
            &ledger,
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &store,
            &maintainer,
            Some(&stale.id)
        )
        .is_err()
    );
    let mut low_budget = config.clone();
    low_budget.max_bytes_per_day = 1;
    assert!(
        product_feedback::intake(
            &source,
            &ledger,
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &low_budget,
            &store,
            &maintainer,
            class
        )
        .is_err()
    );
    product_feedback::intake(
        &source,
        &ledger,
        &Allowed(true),
        &actor,
        &source_channel,
        &receipt.id,
        &config,
        &store,
        &maintainer,
        class,
    )
    .unwrap();
    product_feedback::intake(
        &source,
        &ledger,
        &Allowed(true),
        &actor,
        &source_channel,
        &receipt.id,
        &config,
        &store,
        &maintainer,
        class,
    )
    .unwrap();
    assert_eq!(
        store.tasks(&maintainer, &channel.channel_id).unwrap().len(),
        1
    );
    assert_eq!(
        product_feedback::receipt(
            &source,
            &ledger,
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &store,
            &maintainer
        )
        .unwrap()
        .status,
        "triaged"
    );
    assert!(
        product_feedback::receipt(
            &source,
            &ledger,
            &Allowed(false),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &store,
            &maintainer
        )
        .is_err()
    );
    let other = Actor {
        kind: "user".into(),
        id: "mallory".into(),
        owner: "mallory".into(),
        membership: "other".into(),
    };
    assert!(
        product_feedback::receipt(
            &source,
            &ledger,
            &Allowed(true),
            &other,
            &source_channel,
            &receipt.id,
            &config,
            &store,
            &maintainer
        )
        .is_err()
    );
    // A staged HR pointer survives a fresh database connection, rotates fairly,
    // and is removed only by explicit effect acknowledgement.
    let original_task = store
        .tasks(&maintainer, &channel.channel_id)
        .unwrap()
        .remove(0);
    let hash = "a".repeat(64);
    product_feedback::stage_decision(
        &source,
        &source_channel,
        &receipt.id,
        &original_task.thread_id,
        "product_feedback_evidence",
        "retry-a",
        &hash,
        "1",
        10,
    )
    .unwrap();
    product_feedback::stage_decision(
        &source,
        &source_channel,
        &receipt.id,
        &original_task.thread_id,
        "product_feedback_evidence",
        "retry-b",
        &hash,
        "1",
        11,
    )
    .unwrap();
    assert!(
        product_feedback::stage_decision(
            &source,
            &source_channel,
            &receipt.id,
            &original_task.thread_id,
            "product_feedback_evidence",
            "retry-a",
            &"b".repeat(64),
            "1",
            10
        )
        .is_err()
    );
    assert_eq!(
        product_feedback::next_decision_retry(
            &source,
            &receipt.id,
            &original_task.thread_id,
            "product_feedback_evidence",
            ""
        )
        .unwrap()
        .unwrap()
        .request_id,
        "retry-a"
    );
    assert_eq!(
        product_feedback::next_decision_retry(
            &source,
            &receipt.id,
            &original_task.thread_id,
            "product_feedback_evidence",
            "retry-a"
        )
        .unwrap()
        .unwrap()
        .request_id,
        "retry-b"
    );
    product_feedback::ack_decision(&source, &receipt.id, "product_feedback_evidence", "retry-a")
        .unwrap();
    assert_eq!(
        product_feedback::next_decision_retry(
            &source,
            &receipt.id,
            &original_task.thread_id,
            "product_feedback_evidence",
            ""
        )
        .unwrap()
        .unwrap()
        .request_id,
        "retry-b"
    );
    product_feedback::ack_decision(&source, &receipt.id, "product_feedback_evidence", "retry-b")
        .unwrap();
    let agent = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: "return-agent".into(),
        owner_principal_id: "alice".into(),
        membership_instance: "agent-m".into(),
        session_ref: None,
    };
    source_chat
        .set_member(&alice, &source_channel, &agent, "member", true)
        .unwrap();
    product_feedback::enqueue_return(
        &source,
        &ledger,
        &Allowed(true),
        &actor,
        &source_channel,
        &receipt.id,
        &config,
        &store,
        &maintainer,
    )
    .unwrap();
    assert!(
        product_feedback::deliver_return(
            &source,
            &ledger,
            &Allowed(false),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &agent,
            32,
            &std::sync::atomic::AtomicBool::new(false)
        )
        .is_err()
    );
    assert_eq!(
        product_feedback::deliver_return(
            &source,
            &ledger,
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &agent,
            32,
            &std::sync::atomic::AtomicBool::new(false)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        product_feedback::deliver_return(
            &source,
            &ledger,
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &agent,
            32,
            &std::sync::atomic::AtomicBool::new(false)
        )
        .unwrap(),
        0
    );
    assert!(
        product_feedback::record_evidence(
            &source,
            &receipt.id,
            &config,
            &store,
            &maintainer,
            &Allowed(true),
            product_feedback::EvidenceKind::Release,
            "v1@sha256:abc",
            "forged"
        )
        .is_err()
    );
    assert!(
        product_feedback::record_evidence(
            &source,
            &receipt.id,
            &config,
            &store,
            &maintainer,
            &Allowed(true),
            product_feedback::EvidenceKind::Verification,
            "checks",
            "forged"
        )
        .is_err()
    );
    let task = store
        .tasks(&maintainer, &channel.channel_id)
        .unwrap()
        .remove(0);
    let grant = collaboration::Grant {
        id: "grant".into(),
        node_id: "node".into(),
        owner_principal: "pai".into(),
        member_key: maintainer.member_key(),
        channel_id: channel.channel_id.clone(),
        session_ref: "session".into(),
        project_ref: None,
        allowed_operations: vec!["session.send".into()],
        expires: (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3600) as i64,
        revision: 1,
        enabled: true,
    };
    store.publish_grant(&maintainer, &grant).unwrap();
    let op = store
        .dispatch(
            &maintainer,
            "dispatch",
            &channel.channel_id,
            &task.thread_id,
            "node",
            "grant",
            task.revision,
        )
        .unwrap();
    let lease = store.claim("node", &maintainer).unwrap().unwrap();
    store
        .receipt("node", &maintainer, &op, lease.lease_epoch, "started", None)
        .unwrap();
    store
        .receipt(
            "node",
            &maintainer,
            &op,
            lease.lease_epoch,
            "completed",
            Some("reviewed fix"),
        )
        .unwrap();
    let task = store
        .task(&maintainer, &channel.channel_id, &task.thread_id)
        .unwrap();
    store
        .review(
            &maintainer,
            &channel.channel_id,
            &task.thread_id,
            task.revision,
            &task.result_digest().unwrap(),
            true,
        )
        .unwrap();
    let task = store
        .task(&maintainer, &channel.channel_id, &task.thread_id)
        .unwrap();
    assert_eq!(
        product_feedback::receipt(
            &source,
            &ledger,
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &store,
            &maintainer
        )
        .unwrap()
        .status,
        "fix_ready"
    );
    let release_file = root.join("release-receipt.json");
    let verification_file = root.join("verification-receipt.json");
    let fixed = product_feedback::FixedEvidenceFiles {
        release_receipt: release_file.clone(),
        verification_receipt: verification_file.clone(),
    };
    let release_record = format!(
        "kind=release\ntask_revision={}\ntask_result_sha256={}\noutcome=passed\nrelease_receipt=none\nrelease_version=1.2.3\ncommit_sha=0123456789012345678901234567890123456789\n",
        task.revision,
        task.result_digest().unwrap()
    );
    std::fs::write(&release_file, release_record).unwrap();
    let release_hash = format!(
        "sha256:{:x}",
        Sha256::digest(std::fs::read(&release_file).unwrap())
    );
    assert!(fixed.verify(
        product_feedback::EvidenceKind::Release,
        &release_hash,
        &task,
        None
    ));
    assert!(!fixed.verify(
        product_feedback::EvidenceKind::Release,
        "sha256:forged",
        &task,
        None
    ));
    #[cfg(unix)]
    {
        let link = root.join("release-symlink");
        std::os::unix::fs::symlink(&release_file, &link).unwrap();
        let unsafe_provider = product_feedback::FixedEvidenceFiles {
            release_receipt: link,
            verification_receipt: verification_file.clone(),
        };
        assert!(!unsafe_provider.verify(
            product_feedback::EvidenceKind::Release,
            &release_hash,
            &task,
            None
        ));
    }

    let check_record = format!(
        "kind=verification\ntask_revision={}\ntask_result_sha256={}\noutcome=passed\nrelease_receipt={}\nrelease_version=1.2.3\ncommit_sha=0123456789012345678901234567890123456789\n",
        task.revision,
        task.result_digest().unwrap(),
        release_hash
    );
    std::fs::write(&verification_file, check_record).unwrap();
    let check_hash = format!(
        "sha256:{:x}",
        Sha256::digest(std::fs::read(&verification_file).unwrap())
    );
    assert!(fixed.verify(
        product_feedback::EvidenceKind::Verification,
        &check_hash,
        &task,
        Some(&release_hash)
    ));
    assert!(!fixed.verify(
        product_feedback::EvidenceKind::Verification,
        &check_hash,
        &task,
        Some("wrong-release")
    ));
    // Build an exact v3 historical database in this disposable test root,
    // migrate it offline and exercise the real consumer on that same dataset.
    // The original v5 fixture is retained alongside the migration backup.
    drop(store);
    let canonical_path = root.join("tenants/maintenance/collaboration.sqlite3");
    let v3_path = root.join("tenants/maintenance/synthetic-v3.sqlite3");
    let original = root.join("tenants/maintenance/original-v5.sqlite3");
    let live = rusqlite::Connection::open(&canonical_path).unwrap();
    live.execute("VACUUM INTO ?1", [v3_path.to_str().unwrap()])
        .unwrap();
    drop(live);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&v3_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let historical = rusqlite::Connection::open(&v3_path).unwrap();
    historical.execute_batch("DROP TABLE hosted_grant_desktop; DROP TRIGGER human_request_identity_immutable; DROP TRIGGER human_request_view_immutable_update; DROP TRIGGER human_request_view_immutable_delete; DROP TABLE human_request_views; ALTER TABLE human_requests DROP COLUMN initiator_membership_id; ALTER TABLE human_requests DROP COLUMN initiator_principal_id; PRAGMA user_version=3;").unwrap();
    drop(historical);
    std::fs::rename(&canonical_path, &original).unwrap();
    std::fs::rename(&v3_path, &canonical_path).unwrap();
    let legacy_ref = product_feedback::evidence_source(
        &task.thread_id,
        task.revision,
        product_feedback::EvidenceKind::Release,
        &release_hash,
        None,
    );
    let legacy_spec = Spec {
        kind: "approval".into(),
        question: format!(
            "Approve product feedback release evidence: {}",
            release_hash
        ),
        options: vec![OptionItem {
            id: "approve".into(),
            label: "Approve".into(),
        }],
        eligible: "reviewers".into(),
        expires_at: None,
    };
    let legacy_db =
        rusqlite::Connection::open(root.join("tenants/maintenance/collaboration.sqlite3")).unwrap();
    legacy_db.execute("INSERT INTO human_requests(id,channel_id,thread_id,creator,create_key,spec,source_kind,source_id,source_revision,source_hash,revision,state,created_at) VALUES('legacy-evidence',?1,?2,?3,'legacy-key',?4,?5,?6,?7,?8,2,'answered',1)",rusqlite::params![channel.channel_id,task.thread_id,maintainer.member_key(),serde_json::to_string(&legacy_spec).unwrap(),legacy_ref.kind,legacy_ref.id,legacy_ref.revision,legacy_ref.hash]).unwrap();
    let answer_json = serde_json::to_string(&Answer {
        option_id: Some("approve".into()),
        text: None,
    })
    .unwrap();
    legacy_db.execute("INSERT INTO human_decisions VALUES('legacy-decision','legacy-evidence',1,?1,'legacy-decision-key',?2,'pending',1)",rusqlite::params![maintainer.member_key(),answer_json]).unwrap();
    drop(legacy_db);
    product_feedback::stage_decision(
        &source,
        &source_channel,
        &receipt.id,
        &task.thread_id,
        "product_feedback_evidence",
        "legacy-evidence",
        &legacy_ref.hash,
        &legacy_ref.revision,
        777,
    )
    .unwrap();
    assert!(pharos_chat::SqliteChatStore::open_tenant(&canonical_path, "maintenance").is_err());
    let backup_dir = root.join("hr-v3-backups");
    std::fs::create_dir(&backup_dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&backup_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let backup = backup_dir.join("maintenance-v3.sqlite3");
    pharos_chat::SqliteChatStore::migrate_tenant_v3_to_v4(&canonical_path, "maintenance", &backup)
        .unwrap();
    let saved = rusqlite::Connection::open(&backup).unwrap();
    let version: i64 = saved
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 3);
    assert_eq!(
        saved
            .query_row(
                "SELECT state FROM human_requests WHERE id='legacy-evidence'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "answered"
    );
    drop(saved);
    let restored = backup_dir.join("restored-v3.sqlite3");
    std::fs::copy(&backup, &restored).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&restored, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    pharos_chat::SqliteChatStore::migrate_tenant_v3_to_v4(
        &restored,
        "maintenance",
        &backup_dir.join("restored-backup.sqlite3"),
    )
    .unwrap();
    pharos_chat::SqliteChatStore::open_tenant(&restored, "maintenance").unwrap();
    let store = destination.collaboration().unwrap();
    assert_eq!(
        store
            .human_request_initiator(&maintainer, &channel.channel_id, "legacy-evidence")
            .unwrap(),
        None
    );
    assert!(
        product_feedback::record_evidence(
            &source,
            &receipt.id,
            &config,
            &store,
            &maintainer,
            &Allowed(true),
            product_feedback::EvidenceKind::Release,
            &release_hash,
            "legacy-evidence"
        )
        .is_err()
    );
    assert_eq!(
        product_feedback::next_decision_retry(
            &source,
            &receipt.id,
            &task.thread_id,
            "product_feedback_evidence",
            ""
        )
        .unwrap()
        .unwrap()
        .request_id,
        "legacy-evidence"
    );
    product_feedback::ack_decision(
        &source,
        &receipt.id,
        "product_feedback_evidence",
        "legacy-evidence",
    )
    .unwrap();
    let evidence =
        |kind: product_feedback::EvidenceKind, label: &str, artifact: &str, _prior: &str| {
            let hr = product_feedback_evidence::issue_evidence_request(
                &source,
                &receipt.id,
                &config,
                &store,
                &maintainer,
                &maintainer,
                &channel.channel_id,
                &task.thread_id,
                kind,
                &format!("evidence-{label}"),
                &Allowed(true),
            )
            .unwrap();
            let repeat = product_feedback_evidence::issue_evidence_request(
                &source,
                &receipt.id,
                &config,
                &store,
                &maintainer,
                &maintainer,
                &channel.channel_id,
                &task.thread_id,
                kind,
                &format!("evidence-{label}"),
                &Allowed(true),
            )
            .unwrap();
            assert_eq!(hr.id, repeat.id);
            let preview = product_feedback_evidence::preview_evidence(
                &source,
                &receipt.id,
                &config,
                &store,
                &maintainer,
                &maintainer,
                &channel.channel_id,
                &task.thread_id,
                &hr.id,
                &Allowed(true),
            )
            .unwrap();
            assert_eq!(preview.artifact_hash, artifact);
            assert_eq!(preview.task_revision, task.revision);
            assert_eq!(preview.initiator_principal_id, maintainer.actor_id);
            assert_eq!(
                preview.initiator_membership_id,
                maintainer.membership_instance
            );
            assert_eq!(preview.task_result_digest, task.result_digest().unwrap());
            assert_eq!(preview.release_version, "1.2.3");
            assert_eq!(
                preview.commit_sha,
                "0123456789012345678901234567890123456789"
            );
            let reviewer = chat("evidence-reviewer", "reviewer-membership");
            store
                .set_member(
                    &maintainer,
                    &channel.channel_id,
                    &reviewer,
                    "reviewer",
                    true,
                )
                .unwrap();
            let reviewer_preview = product_feedback_evidence::preview_evidence(
                &source,
                &receipt.id,
                &config,
                &store,
                &maintainer,
                &reviewer,
                &channel.channel_id,
                &task.thread_id,
                &hr.id,
                &Allowed(true),
            )
            .unwrap();
            product_feedback_evidence::confirm_evidence_view(
                &source,
                &receipt.id,
                &config,
                &store,
                &maintainer,
                &reviewer,
                &channel.channel_id,
                &task.thread_id,
                &hr.id,
                &reviewer_preview.source_hash,
                &reviewer_preview.source_revision,
                &Allowed(true),
            )
            .unwrap();
            store
                .set_member(
                    &maintainer,
                    &channel.channel_id,
                    &reviewer,
                    "reviewer",
                    false,
                )
                .unwrap();
            assert!(
                product_feedback_evidence::decide_evidence(
                    &source,
                    &receipt.id,
                    &config,
                    &store,
                    &maintainer,
                    &reviewer,
                    &channel.channel_id,
                    &task.thread_id,
                    &hr.id,
                    hr.revision,
                    &format!("revoked-{label}"),
                    &Answer {
                        option_id: Some("approve".into()),
                        text: None
                    },
                    &reviewer_preview.source_hash,
                    &reviewer_preview.source_revision,
                    &Allowed(true)
                )
                .is_err()
            );
            let answer = Answer {
                option_id: Some("approve".into()),
                text: None,
            };
            assert!(
                destination
                    .decide_human_request(
                        &maintainer,
                        &channel.channel_id,
                        &hr.id,
                        hr.revision,
                        &format!("generic-{label}"),
                        &answer
                    )
                    .is_err()
            );
            assert!(
                product_feedback_evidence::decide_evidence(
                    &source,
                    &receipt.id,
                    &config,
                    &store,
                    &maintainer,
                    &maintainer,
                    &channel.channel_id,
                    &task.thread_id,
                    &hr.id,
                    hr.revision,
                    &format!("approve-{label}"),
                    &answer,
                    &preview.source_hash,
                    &preview.source_revision,
                    &Allowed(true)
                )
                .is_err()
            );
            assert!(
                product_feedback_evidence::confirm_evidence_view(
                    &source,
                    &receipt.id,
                    &config,
                    &store,
                    &maintainer,
                    &maintainer,
                    &channel.channel_id,
                    &task.thread_id,
                    &hr.id,
                    "bad-hash",
                    &preview.source_revision,
                    &Allowed(true)
                )
                .is_err()
            );
            product_feedback_evidence::confirm_evidence_view(
                &source,
                &receipt.id,
                &config,
                &store,
                &maintainer,
                &maintainer,
                &channel.channel_id,
                &task.thread_id,
                &hr.id,
                &preview.source_hash,
                &preview.source_revision,
                &Allowed(true),
            )
            .unwrap();
            let fixed_path = match kind {
                product_feedback::EvidenceKind::Release => &release_file,
                product_feedback::EvidenceKind::Verification => &verification_file,
            };
            let original_bytes = std::fs::read(fixed_path).unwrap();
            std::fs::write(fixed_path, b"changed").unwrap();
            assert!(matches!(
                product_feedback_evidence::issue_evidence_request(
                    &source,
                    &receipt.id,
                    &config,
                    &store,
                    &maintainer,
                    &maintainer,
                    &channel.channel_id,
                    &task.thread_id,
                    kind,
                    &format!("evidence-{label}"),
                    &Allowed(true)
                ),
                Err(Error::Conflict)
            ));
            assert!(
                product_feedback_evidence::decide_evidence(
                    &source,
                    &receipt.id,
                    &config,
                    &store,
                    &maintainer,
                    &maintainer,
                    &channel.channel_id,
                    &task.thread_id,
                    &hr.id,
                    hr.revision,
                    &format!("approve-{label}"),
                    &answer,
                    &preview.source_hash,
                    &preview.source_revision,
                    &Allowed(true)
                )
                .is_err()
            );
            std::fs::write(fixed_path, original_bytes).unwrap();
            assert!(
                product_feedback_evidence::decide_evidence(
                    &source,
                    &receipt.id,
                    &config,
                    &store,
                    &maintainer,
                    &maintainer,
                    &channel.channel_id,
                    &task.thread_id,
                    &hr.id,
                    hr.revision,
                    &format!("approve-{label}"),
                    &answer,
                    &preview.source_hash,
                    "old-revision",
                    &Allowed(true)
                )
                .is_err()
            );
            product_feedback_evidence::decide_evidence(
                &source,
                &receipt.id,
                &config,
                &store,
                &maintainer,
                &maintainer,
                &channel.channel_id,
                &task.thread_id,
                &hr.id,
                hr.revision,
                &format!("approve-{label}"),
                &answer,
                &preview.source_hash,
                &preview.source_revision,
                &Allowed(true),
            )
            .unwrap();
            assert!(
                product_feedback::record_evidence(
                    &source,
                    &receipt.id,
                    &config,
                    &store,
                    &maintainer,
                    &Allowed(false),
                    kind,
                    artifact,
                    &hr.id
                )
                .is_err()
            );
            product_feedback::record_evidence(
                &source,
                &receipt.id,
                &config,
                &store,
                &maintainer,
                &Allowed(true),
                kind,
                artifact,
                &hr.id,
            )
            .unwrap();
            product_feedback::record_evidence(
                &source,
                &receipt.id,
                &config,
                &store,
                &maintainer,
                &Allowed(true),
                kind,
                artifact,
                &hr.id,
            )
            .unwrap();
        };
    evidence(
        product_feedback::EvidenceKind::Release,
        "release",
        &release_hash,
        "",
    );
    assert_eq!(
        product_feedback::receipt(
            &source,
            &ledger,
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &store,
            &maintainer
        )
        .unwrap()
        .status,
        "released"
    );
    evidence(
        product_feedback::EvidenceKind::Verification,
        "verification",
        &check_hash,
        &release_hash,
    );
    assert_eq!(
        product_feedback::receipt(
            &source,
            &ledger,
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &store,
            &maintainer
        )
        .unwrap()
        .status,
        "verified"
    );
    ledger
        .store_verified_event(
            "fixed", "product", 42, 7, "reopened", &[5u8; 32], "issue", "reopened",
        )
        .unwrap();
    ledger.link_verified_event(10).unwrap();
    let source_reopen = Source {
        kind: "product_feedback_reopen".into(),
        id: task.thread_id.clone(),
        revision: task.revision.to_string(),
        hash: hex::encode([5u8; 32]),
    };
    let reopen_spec = Spec {
        kind: "approval".into(),
        question: "Reopen product feedback after verified issue event.".into(),
        options: vec![OptionItem {
            id: "approve".into(),
            label: "Approve".into(),
        }],
        eligible: "reviewers".into(),
        expires_at: None,
    };
    let reopen_hr = store
        .create_human_request(
            &maintainer,
            &channel.channel_id,
            &task.thread_id,
            "reopen-approval",
            &reopen_spec,
            &source_reopen,
        )
        .unwrap();
    assert!(
        product_feedback::reopen(
            &source,
            &ledger,
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &store,
            &maintainer,
            "reopened",
            &reopen_hr.id
        )
        .is_err()
    );
    destination
        .decide_human_request(
            &maintainer,
            &channel.channel_id,
            &reopen_hr.id,
            reopen_hr.revision,
            "approve-reopen",
            &Answer {
                option_id: Some("approve".into()),
                text: None,
            },
        )
        .unwrap();
    assert!(
        product_feedback::reopen(
            &source,
            &ledger,
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &store,
            &maintainer,
            "delivery",
            &reopen_hr.id
        )
        .is_err()
    );
    product_feedback::reopen(
        &source,
        &ledger,
        &Allowed(true),
        &actor,
        &source_channel,
        &receipt.id,
        &config,
        &store,
        &maintainer,
        "reopened",
        &reopen_hr.id,
    )
    .unwrap();
    product_feedback::reopen(
        &source,
        &ledger,
        &Allowed(true),
        &actor,
        &source_channel,
        &receipt.id,
        &config,
        &store,
        &maintainer,
        "reopened",
        &reopen_hr.id,
    )
    .unwrap();
    assert_eq!(
        store.tasks(&maintainer, &channel.channel_id).unwrap().len(),
        2
    );
    product_feedback::enqueue_return(
        &source,
        &ledger,
        &Allowed(true),
        &actor,
        &source_channel,
        &receipt.id,
        &config,
        &store,
        &maintainer,
    )
    .unwrap();
    assert_eq!(
        product_feedback::deliver_return(
            &source,
            &ledger,
            &Allowed(true),
            &actor,
            &source_channel,
            &receipt.id,
            &config,
            &agent,
            32,
            &std::sync::atomic::AtomicBool::new(false)
        )
        .unwrap(),
        1
    );
    // Reopen updates the authoritative active thread. Only that thread may
    // stage decisions; complete it, record fresh evidence, then reopen again.
    let second_task = store
        .tasks(&maintainer, &channel.channel_id)
        .unwrap()
        .into_iter()
        .find(|t| t.thread_id != task.thread_id)
        .unwrap();
    let op2 = store
        .dispatch(
            &maintainer,
            "dispatch-second",
            &channel.channel_id,
            &second_task.thread_id,
            "node",
            "grant",
            second_task.revision,
        )
        .unwrap();
    let lease2 = store.claim("node", &maintainer).unwrap().unwrap();
    store
        .receipt(
            "node",
            &maintainer,
            &op2,
            lease2.lease_epoch,
            "started",
            None,
        )
        .unwrap();
    store
        .receipt(
            "node",
            &maintainer,
            &op2,
            lease2.lease_epoch,
            "completed",
            Some("reviewed fix"),
        )
        .unwrap();
    let awaiting2 = store
        .task(&maintainer, &channel.channel_id, &second_task.thread_id)
        .unwrap();
    store
        .review(
            &maintainer,
            &channel.channel_id,
            &second_task.thread_id,
            awaiting2.revision,
            &awaiting2.result_digest().unwrap(),
            true,
        )
        .unwrap();
    let second_task = store
        .task(&maintainer, &channel.channel_id, &second_task.thread_id)
        .unwrap();
    let hr2 = product_feedback_evidence::issue_evidence_request(
        &source,
        &receipt.id,
        &config,
        &store,
        &maintainer,
        &maintainer,
        &channel.channel_id,
        &second_task.thread_id,
        product_feedback::EvidenceKind::Release,
        "second-evidence",
        &Allowed(true),
    )
    .unwrap();
    let preview2 = product_feedback_evidence::preview_evidence(
        &source,
        &receipt.id,
        &config,
        &store,
        &maintainer,
        &maintainer,
        &channel.channel_id,
        &second_task.thread_id,
        &hr2.id,
        &Allowed(true),
    )
    .unwrap();
    let evidence_hash = preview2.source_hash.clone();
    product_feedback_evidence::confirm_evidence_view(
        &source,
        &receipt.id,
        &config,
        &store,
        &maintainer,
        &maintainer,
        &channel.channel_id,
        &second_task.thread_id,
        &hr2.id,
        &preview2.source_hash,
        &preview2.source_revision,
        &Allowed(true),
    )
    .unwrap();
    product_feedback_evidence::decide_evidence(
        &source,
        &receipt.id,
        &config,
        &store,
        &maintainer,
        &maintainer,
        &channel.channel_id,
        &second_task.thread_id,
        &hr2.id,
        hr2.revision,
        "approve-second-evidence",
        &Answer {
            option_id: Some("approve".into()),
            text: None,
        },
        &preview2.source_hash,
        &preview2.source_revision,
        &Allowed(true),
    )
    .unwrap();
    assert!(
        product_feedback::stage_decision(
            &source,
            &source_channel,
            &receipt.id,
            &task.thread_id,
            "product_feedback_evidence",
            &hr2.id,
            &evidence_hash,
            &second_task.revision.to_string(),
            20
        )
        .is_err()
    );
    assert!(
        product_feedback::stage_decision(
            &source,
            &source_channel,
            &receipt.id,
            "foreign-thread",
            "product_feedback_evidence",
            &hr2.id,
            &evidence_hash,
            &second_task.revision.to_string(),
            20
        )
        .is_err()
    );
    product_feedback::stage_decision(
        &source,
        &source_channel,
        &receipt.id,
        &second_task.thread_id,
        "product_feedback_evidence",
        &hr2.id,
        &evidence_hash,
        &second_task.revision.to_string(),
        20,
    )
    .unwrap();
    product_feedback::record_evidence(
        &source,
        &receipt.id,
        &config,
        &store,
        &maintainer,
        &Allowed(true),
        product_feedback::EvidenceKind::Release,
        &release_hash,
        &hr2.id,
    )
    .unwrap();
    product_feedback::ack_decision(&source, &receipt.id, "product_feedback_evidence", &hr2.id)
        .unwrap();
    ledger
        .store_verified_event(
            "fixed",
            "product",
            42,
            7,
            "reopened-again",
            &[6u8; 32],
            "issue",
            "reopened",
        )
        .unwrap();
    ledger.link_verified_event(10).unwrap();
    let reopen_source2 = Source {
        kind: "product_feedback_reopen".into(),
        id: second_task.thread_id.clone(),
        revision: second_task.revision.to_string(),
        hash: hex::encode([6u8; 32]),
    };
    let reopen_hr2 = store
        .create_human_request(
            &maintainer,
            &channel.channel_id,
            &second_task.thread_id,
            "reopen-again",
            &reopen_spec,
            &reopen_source2,
        )
        .unwrap();
    destination
        .decide_human_request(
            &maintainer,
            &channel.channel_id,
            &reopen_hr2.id,
            reopen_hr2.revision,
            "approve-reopen-again",
            &Answer {
                option_id: Some("approve".into()),
                text: None,
            },
        )
        .unwrap();
    product_feedback::stage_decision(
        &source,
        &source_channel,
        &receipt.id,
        &second_task.thread_id,
        "product_feedback_reopen",
        &reopen_hr2.id,
        &reopen_source2.hash,
        &reopen_source2.revision,
        21,
    )
    .unwrap();
    product_feedback::reopen(
        &source,
        &ledger,
        &Allowed(true),
        &actor,
        &source_channel,
        &receipt.id,
        &config,
        &store,
        &maintainer,
        "reopened-again",
        &reopen_hr2.id,
    )
    .unwrap();
    product_feedback::ack_decision(
        &source,
        &receipt.id,
        "product_feedback_reopen",
        &reopen_hr2.id,
    )
    .unwrap();
    assert_eq!(
        store.tasks(&maintainer, &channel.channel_id).unwrap().len(),
        3
    );
    let security_input = Submission {
        security_class: SecurityClass::PrivateSecurity,
        ..input.clone()
    };
    let second = ledger
        .submit(
            &Allowed(true),
            &actor,
            &source_channel,
            &config.target,
            "security",
            &security_input,
        )
        .unwrap();
    product_feedback::intake(
        &source,
        &ledger,
        &Allowed(true),
        &actor,
        &source_channel,
        &second.id,
        &config,
        &store,
        &maintainer,
        None,
    )
    .unwrap();
    assert_eq!(
        store.tasks(&maintainer, &channel.channel_id).unwrap().len(),
        3
    );
    assert_eq!(
        store.tasks(&maintainer, &security_channel).unwrap().len(),
        1
    );
    assert!(
        source
            .human_requests(&alice, &source_channel, Some(&source_thread))
            .unwrap()
            .iter()
            .any(|r| r.source_kind == "product_security")
    );
}

#[test]
fn product_namespace_initialize_is_atomic_strict_and_tenant_bound() {
    let root = std::env::temp_dir().join(format!("pharos-pf-schema-{}", uuid::Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&root).unwrap();
    let rt = catalog
        .bootstrap(&TenantId::parse("source").unwrap())
        .unwrap();
    // A different namespace is not a product-feedback schema collision.
    Ledger::initialize(&rt).unwrap();
    assert!(product_feedback::initialize_interrupted(&rt).is_err());
    let db = rt.open_database().unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE substr(name,1,3)='pf_'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        count, 0,
        "interrupted transaction must roll back all PF tables"
    );
    drop(db);
    product_feedback::initialize(&rt).unwrap();
    product_feedback::open(&rt).unwrap();
    product_feedback::initialize(&rt).unwrap();
    let db = rt.open_database().unwrap();
    db.execute("UPDATE pf_meta SET tenant='another-tenant'", [])
        .unwrap();
    assert!(product_feedback::open(&rt).is_err());
    assert!(product_feedback::initialize(&rt).is_err());
    drop(db);
    let partial = catalog
        .bootstrap(&TenantId::parse("partial").unwrap())
        .unwrap();
    partial
        .open_database()
        .unwrap()
        .execute_batch("CREATE TABLE pf_meta(version INTEGER NOT NULL,tenant TEXT NOT NULL)")
        .unwrap();
    assert!(product_feedback::initialize(&partial).is_err());
    assert!(product_feedback::open(&partial).is_err());
    let unknown = catalog
        .bootstrap(&TenantId::parse("unknown").unwrap())
        .unwrap();
    product_feedback::initialize(&unknown).unwrap();
    unknown
        .open_database()
        .unwrap()
        .execute_batch("CREATE TABLE pf_unrecognized(value TEXT)")
        .unwrap();
    assert!(product_feedback::open(&unknown).is_err());
    assert!(product_feedback::initialize(&unknown).is_err());
}
