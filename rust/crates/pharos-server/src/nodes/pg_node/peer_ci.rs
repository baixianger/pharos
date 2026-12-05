//! CI-only regression against the disposable service prepared by ci_pg_identity_gate.py.
use super::*;

#[tokio::test]
#[ignore = "requires the isolated CI-owned PostgreSQL 18 service"]
async fn pg_node_peer_ci() {
    let stage = std::cell::Cell::new("config");
    let result: Result<(), ()> = async {
        let path = PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").ok_or(())?);
        let cfg: serde_json::Value = serde_json::from_slice(&private_read(&path)?).map_err(|_| ())?;
        let get = |key: &str| cfg.get(key).and_then(|v| v.as_str()).map(str::to_owned).ok_or(());
        let app = get("app_url")?;
        let migration = get("migration_url")?;
        let mut needles = Vec::new();
        for (raw, role) in [(&app, "pharos_identity_app"), (&migration, "pharos_identity_migrator")] {
            let url = url::Url::parse(raw).map_err(|_| ())?;
            if url.scheme() != "postgresql" || url.host_str() != Some("postgres") || url.port() != Some(5432)
                || url.username() != role || url.path() != "/pharos_identity_test" { return Err(()); }
            let password = url.password().filter(|p| !p.is_empty()).ok_or(())?;
            needles.extend([raw.clone(), password.to_owned()]);
        }
        let session_tokens: Vec<_> = (0..2).map(|_| format!("ci-peer-token-{}", uuid::Uuid::new_v4())).collect();
        let node_tokens: Vec<_> = (1u8..=3).map(|i| format!("phn1_{}", hex::encode([i; 32]))).collect();
        needles.extend(session_tokens.iter().cloned());
        let replacement_token=format!("phn1_{}",hex::encode([9u8;32]));
        needles.push(replacement_token.clone());
        needles.push(replacement_token[5..].to_owned());
        needles.extend(node_tokens.iter().cloned());
        needles.extend(node_tokens.iter().map(|token| token[5..].to_owned()));
        let guard = PgSecretGuard::new(needles);
        let work: Result<(), ()> = async {
            stage.set("initialize");
            let identity = PgIdentityStore::open(&app).await.map_err(|_| ())?;
            let owner = crate::identity::control_connect(&migration, false).await.map_err(|_| ())?;
            let row = owner.query_one_raw(Statement::from_string(DbBackend::Postgres,
                "SELECT current_setting('server_version_num')::int AS version".to_owned())).await.map_err(|_| ())?.ok_or(())?;
            let version: i32 = row.try_get("", "version").map_err(|_| ())?;
            if !(180000..190000).contains(&version) { return Err(()); }
            PgNodeStore::initialize(&migration, &identity).await.map_err(|_| ())?;
            let store = PgNodeStore::open(&identity).await.map_err(|_| ())?;
            let reader = crate::nodes::PgNodePeerReader::open(&identity).await.map_err(|_| ())?;
            let mut sessions = Vec::new();
            for (index, principal) in [get("principal_a")?, get("principal_b")?].into_iter().enumerate() {
                let session_id = format!("ci-peer-{}", uuid::Uuid::new_v4());
                let session_token = &session_tokens[index];
                owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                    "INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES($1,$2,$3,now()+interval '1 hour',now(),now())",
                    vec![session_id.into(), session_token.as_str().to_owned().into(), principal.into()])).await.map_err(|_| ())?;
                let mut headers = axum::http::HeaderMap::new();
                headers.insert(axum::http::header::AUTHORIZATION, format!("Bearer {session_token}").parse().map_err(|_| ())?);
                let authority = PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-node-fixture-secret-0123456789")
                    .base_url("http://localhost:12345".to_owned()).base_path("/auth"), &identity).await.map_err(|_| ())?;
                sessions.push(authority.authenticate(&headers).await.map_err(|_| ())?.ok_or(())?);
            }
            stage.set("enroll");
            let tenant_a = TenantId::parse(&get("tenant_a")?).map_err(|_| ())?;
            owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                "INSERT INTO pharos_identity.member (id,\"organizationId\",\"userId\",role,\"createdAt\") VALUES ($1,$2,$3,'member',now())",
                vec!["ci-peer-member-b-in-a".into(), get("organization_a")?.into(), get("principal_b")?.into()]))
                .await.map_err(|_| ())?;
            let mut bindings = Vec::new();
            let mut tokens = Vec::new();
            let mut proofs = Vec::new();
            for (index, (session, tenant, principal)) in [(&sessions[0], &tenant_a, get("principal_a")?),
                (&sessions[0], &tenant_a, get("principal_a")?), (&sessions[1], &tenant_a, get("principal_b")?)].into_iter().enumerate() {
                let challenge = store.challenge(session, tenant, "https://fixture.invalid").await.map_err(|_| ())?;
                let key = SigningKey::from_bytes(&[(index + 21) as u8; 32]);
                let proof = EnrollmentProof { version: 1, server_origin: "https://fixture.invalid".into(), tenant: tenant.as_str().into(),
                    principal, challenge_id: challenge.id, nonce: challenge.nonce, expires_at: challenge.expires_at,
                    local_node_id: format!("ci-peer-{index}"), public_key: hex::encode(key.verifying_key().as_bytes()) };
                let signature = hex::encode(key.sign(&proof.canonical_bytes().map_err(|_| ())?).to_bytes());
                let token = node_tokens[index].clone();
                let (binding, _) = store.enroll_synthetic(session, tenant, "https://fixture.invalid", &proof, &signature, token.clone()).await.map_err(|_| ())?;
                bindings.push(binding); tokens.push(token); proofs.push(proof);
            }
            stage.set("same_owner_and_revocation");
            let (_, peers) = reader.read(&tokens[0], &tenant_a).await.map_err(|_| ())?;
            if peers.len() != 1 || peers[0].node_id != bindings[1].node_id { return Err(()); }
            if !reader.read(&tokens[2], &tenant_a).await.map_err(|_| ())?.1.is_empty() { return Err(()); }
            store.revoke(&sessions[0], &tenant_a, &bindings[1].node_id).await.map_err(|_| ())?;
            if !reader.read(&tokens[0], &tenant_a).await.map_err(|_| ())?.1.is_empty() { return Err(()); }
            stage.set("membership_change");
            let member = get("membership_a")?;
            let changed = owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                "UPDATE pharos_identity.member SET id=$1 WHERE id=$2", vec!["ci-peer-replaced-member".into(), member.into()])).await.map_err(|_| ())?.rows_affected();
            if changed != 1 || !matches!(reader.read(&tokens[0], &tenant_a).await, Err(NodeCredentialError::Denied)) { return Err(()); }
            stage.set("requester_revocation");
            // Restore membership to use the authenticated owner's ordinary revoke route.
            owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                "UPDATE pharos_identity.member SET id=$1 WHERE id=$2", vec![get("membership_a")?.into(), "ci-peer-replaced-member".into()])).await.map_err(|_| ())?;
            store.revoke(&sessions[0], &tenant_a, &bindings[0].node_id).await.map_err(|_| ())?;
            if !matches!(reader.read(&tokens[0], &tenant_a).await, Err(NodeCredentialError::InvalidCredential)) { return Err(()); }
            stage.set("same_key_new_credential");
            let challenge=store.challenge(&sessions[0],&tenant_a,"https://fixture.invalid").await.map_err(|_| ())?;
            let proof=EnrollmentProof{challenge_id:challenge.id,nonce:challenge.nonce,expires_at:challenge.expires_at,..proofs[0].clone()};
            let key=SigningKey::from_bytes(&[21;32]);
            let signature=hex::encode(key.sign(&proof.canonical_bytes().map_err(|_| ())?).to_bytes());
            let replacement=replacement_token.clone();
            store.enroll_synthetic(&sessions[0],&tenant_a,"https://fixture.invalid",&proof,&signature,replacement.clone()).await.map_err(|_| ())?;
            if !matches!(reader.read(&tokens[0],&tenant_a).await,Err(NodeCredentialError::InvalidCredential)) || reader.read(&replacement,&tenant_a).await.is_err() {return Err(())}
            Ok(())
        }.with_subscriber(guard.subscriber()).await;
        if !guard.safe_and_observed() { return Err(()); }
        work
    }.await;
    assert!(
        result.is_ok(),
        "CI PG Node peer fixture failed at {}; details suppressed",
        stage.get()
    );
}
