---
summary: Iroh 1.4.1 already selects its own direct/relay paths with biased RTT and anti-flapping; independent Pharos TCP-to-Iroh failover is separate and remains research, not an approved implementation change.
---

# Transport adaptation research

The user's questions about automatic routing are research requests, not design assertions or authorization to change the transport plan. Preserve independent authenticated TCP and Iroh paths while evaluating alternatives. No automatic cross-transport retry is implemented by this research.

## Verified dependency behavior

The current `rust/Cargo.lock` pins Iroh **1.4.1**. Its downloaded primary source installs `BiasedRttPathSelector::default()` in `src/endpoint.rs`. The default selector in `src/socket/biased_rtt_path_selector.rs`:

- Prefers available primary IP paths; relay is a backup tier.
- Ranks paths within a tier by biased round-trip time, giving IPv6 a 3 ms preference.
- Switches within a tier only for an improvement of at least 5 ms, reducing oscillation; tier changes do not use that threshold.

Thus “always chooses the fastest path” is too strong: this policy measures latency, includes preferences and stability thresholds, and does not optimize every workload's throughput. These constants describe this dependency version, not a Pharos public contract. Static source inspection does not prove runtime continuity on our physical Macs.

Iroh's [multipath release description](https://www.iroh.computer/blog/iroh-0-96-0-the-quic-multipaths-to-1-0) describes multiple paths inside a QUIC connection. Its historical 0.96 network-change regression must not be assumed present or absent in 1.4.1 without checking that version. The [earlier design explanation](https://www.iroh.computer/blog/iroh-on-QUIC-multipath) supplies background, not current-version acceptance.

[Tailscale connection documentation](https://tailscale.com/docs/reference/connection-types) separately describes direct, peer-relay and DERP routes, including fallback from direct to relay when conditions change. Tailscale's internal adaptation does not select between Pharos's independent TCP and Iroh transports.

## Implications to evaluate

Iroh can potentially handle both LAN and WAN IP paths when candidate addresses are known, with relay fallback. Bonjour is address discovery, not an authentication mechanism or a requirement to use a separate TCP transport. Tailscale may also provide an IP path visible to an Iroh endpoint; whether that path is discovered, permitted and selected in our configuration needs measurement.

A single Iroh path-selection layer could reduce duplicated routing logic. Keeping independent TCP preserves a separate transport and operational option. Neither choice is approved by this note. Before proposing a change, compare actual connection setup, relay dependence, LAN behavior, restrictive networks, failure detection and recovery on our supported platforms.

## Evidence still required

Observe actual Iroh path metadata before and after a controlled route interruption without disconnecting the operator's management connection. Check request identity, acknowledgments and provider effects: a missing response does not establish that a send was never executed. Do not blindly retry writes after switching transport.

An offline owner must remain offline; a healthy local backend cannot replace the remote owner or its native Session. Owner identity and scoped authorization must remain invariant across any future route change.

Research status: source-verified behavior and candidate approaches only. Physical network-switch continuity, fallback timing and an implementation recommendation remain open.

## Follow-up research — explicit user delegation — 2026-11-21

A dedicated research Agent examined stability, LAN, Tailscale, NAT traversal and relay using the locked1.4.1 and netwatch0.19.3 source plus official upstream releases. Parent review independently checked the selector, N0 preset, Pkarr relay-only publisher and local-address enumeration. Detailed report: [routing study](../internal/research/2026-11-21_iroh-routing-study.md). No implementation, dependency upgrade, default-profile or network change was performed.

- Iroh supports candidate IP/direct and relay paths, but the default does not enforce LAN > Tailscale > NAT traversal > relay. All IP paths share the primary tier; relay is backup. See the [exact1.4.1 selector](https://raw.githubusercontent.com/n0-computer/iroh/v1.4.1/iroh/src/socket/biased_rtt_path_selector.rs).
- Same-LAN direct connectivity is possible once an appropriate address is known. The [N0 preset](https://raw.githubusercontent.com/n0-computer/iroh/v1.4.1/iroh/src/endpoint/presets.rs) installs DNS/Pkarr and relays, not mDNS. Default Pkarr publication is relay-only; initial offline-LAN discovery therefore needs explicit address exchange or added local lookup. Existing Bonjour TCP advertisements are not automatically Iroh UDP addresses.
- netwatch0.19.3 includes an up, OS-enumerated Tailscale100.x IPv4 as an ordinary candidate in principle; no Tailscale-specific discovery or priority is present in that enumeration. This is source inference, not a Mac utun candidate/path measurement. IPv6 ULA may be excluded when regular addresses exist. A Tailscale path may itself use its relay, so Iroh direct-IP does not establish a physically direct path.
- Current upstream stable [1.5.0](https://github.com/n0-computer/iroh/releases/tag/v1.5.0), dated Nov19, adds path/stream controls and fixes. Those release notes do not prove stability on Pharos or resolve retained native-provider stalls;1.4.1 stays pinned pending a separately verified upgrade decision.

Recommendation remains to verify whether unified Iroh meets the product need before proposing removal of independent TCP. Required evidence is actual selected path/events, cold-start LAN discovery, Tailscale candidate inclusion and route, NAT/direct/relay-only cases, path loss/restore, and durable request receipts with no unknown-write replay. Existing RPC counters and repeated real-provider success do not substitute for those tests.
