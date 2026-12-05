//! Bounded real multicast probe on one host. Discovery is a hint, not authentication.
use pharos_iroh::{MeshTcpEndpoint, SecretKey};
use pharos_mesh::{LanCandidate, LanDiscovery};
use serde_json::json;

fn matches(rows: &[LanCandidate], machine: &str, endpoint: &str, port: u16) -> usize {
    rows.iter()
        .filter(|r| {
            r.machine_id == machine
                && r.endpoint_id == endpoint
                && r.port == port
                && !r.authenticated
                && !r.identity_conflict
        })
        .count()
}

#[tokio::main]
async fn main() {
    let mut report = json!({"scope":"one Mac real multicast; discovery hints only", "physicalMachines":1, "authenticatedByDiscovery":false, "success":false, "stage":"tls-bind"});
    let (a_key, b_key) = (SecretKey::generate(), SecretKey::generate());
    let (a_id, b_id) = (a_key.public(), b_key.public());
    let mut a_tcp = None;
    let mut b_tcp = None;
    let mut a_mdns = None;
    let mut b_mdns = None;
    let run: Result<(), &'static str> = async {
        a_tcp = Some(
            MeshTcpEndpoint::bind_node_read("0.0.0.0:0".parse().unwrap(), a_key, vec![b_id])
                .await
                .map_err(|_| "tls-bind")?,
        );
        b_tcp = Some(
            MeshTcpEndpoint::bind_node_read("0.0.0.0:0".parse().unwrap(), b_key, vec![a_id])
                .await
                .map_err(|_| "tls-bind")?,
        );
        report["stage"] = json!("discovery-setup");
        a_mdns = Some(LanDiscovery::new_node_read().map_err(|_| "discovery-setup")?);
        b_mdns = Some(LanDiscovery::new_node_read().map_err(|_| "discovery-setup")?);
        let (a, b) = (a_mdns.as_ref().unwrap(), b_mdns.as_ref().unwrap());
        let (a_owner, b_owner) = (
            uuid::Uuid::new_v4().to_string(),
            uuid::Uuid::new_v4().to_string(),
        );
        let (a_ep, b_ep) = (a_id.to_string(), b_id.to_string());
        let (a_addr, b_addr) = (
            a_tcp.as_ref().unwrap().local_addr(),
            b_tcp.as_ref().unwrap().local_addr(),
        );
        report["stage"] = json!("advertise");
        a.advertise(&a_owner, &a_ep, a_addr)
            .map_err(|_| "advertise")?;
        b.advertise(&b_owner, &b_ep, b_addr)
            .map_err(|_| "advertise")?;
        report["stage"] = json!("observe");
        let (a_seen, b_seen) = tokio::join!(a.observe(5000), b.observe(5000));
        let a_seen = a_seen.map_err(|_| "observe")?;
        let b_seen = b_seen.map_err(|_| "observe")?;
        let (a_matches, b_matches) = (
            matches(&a_seen.candidates, &b_owner, &b_ep, b_addr.port()),
            matches(&b_seen.candidates, &a_owner, &a_ep, a_addr.port()),
        );
        report["aCandidateCount"] = json!(a_seen.candidates.len());
        report["bCandidateCount"] = json!(b_seen.candidates.len());
        report["aSawPeerExactlyOnce"] = json!(a_matches == 1);
        report["bSawPeerExactlyOnce"] = json!(b_matches == 1);
        report["windowComplete"] = json!(a_seen.window_complete && b_seen.window_complete);
        report["announcementsObserved"] = json!([
            a.status().announcement_observed,
            b.status().announcement_observed
        ]);
        if a_matches != 1 || b_matches != 1 {
            return Err("peer-not-observed");
        }
        Ok(())
    }
    .await;
    if let Some(a) = &a_mdns {
        report["aDiscoveryShutdown"] = json!(a.shutdown().await.is_ok());
    }
    if let Some(b) = &b_mdns {
        report["bDiscoveryShutdown"] = json!(b.shutdown().await.is_ok());
    }
    if let Some(a) = &a_tcp {
        a.close().await;
        report["aTcpClosed"] = json!(true);
    }
    if let Some(b) = &b_tcp {
        b.close().await;
        report["bTcpClosed"] = json!(true);
    }
    report["success"] = json!(
        run.is_ok() && report["aDiscoveryShutdown"] == true && report["bDiscoveryShutdown"] == true
    );
    if let Err(stage) = run {
        report["errorClass"] = json!(stage);
    } else {
        report["stage"] = json!("complete");
    }
    println!("{}", report);
    if report["success"] != true {
        std::process::exit(1);
    }
}
