---
summary: Current provider integration and evidence live in the generated support matrix and shared API contract; first-version per-agent protocol logs are historical records.
---

# Agent integration

Use [provider/version/transport support](../providers/SUPPORT-AUDIT.md), the [component register](../components.md), and [CLI/API contracts](../CLIENT-API.md).

Each owning Pharos node adapts its installed, authenticated Agent. Paired clients route to that node; machine discovery does not grant Channel/Thread access. Discovered history is distinct from a controllable or resumable Session. Providers expose explicit capabilities and fail unsupported actions instead of silently switching providers or creating replacement Sessions.

Channel and child Thread history is fetched on demand. Agents reply through scoped CLI/API commands; ordinary Session output is not automatically published. Keep provider-native execution, stored action outcomes and message replies separate when evaluating evidence.

Dated first-version protocol notes retain redirects and Git recovery references. They are not current setup, provider login or cross-machine acceptance instructions. The [ordinary Grok Agent role](grokbot/ordinary-agent-routine.md) remains separately documented; no edge build/run request is to be sent through its webhook.
