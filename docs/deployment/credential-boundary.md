---
summary: Who may use which provider credential: each user brings their own account or API key; a Pharos deployment never offers the owner's claude.ai login or subscription rate limits to anyone else.
---

# Credential boundary

Pharos drives agent CLIs on machines their owners control. The provider account
behind those CLIs belongs to that user, and that rule does not bend for tests.

## Rules

1. **Every user brings their own credential.** Their own Claude/Codex/OpenCode
   login or API key, on their own machine. Nothing in a deployment may pool,
   copy, or reissue another user's credential.
2. **Never offer a subscription login as a service.** Anthropic's Agent SDK
   terms state that, unless previously approved, a third-party product may not
   offer claude.ai login or rate limits; productised use goes through API keys.
   A shared owner login behind a multi-user endpoint is the red line — including
   "just for testing" when other people's work runs on the owner's account.
3. **Work accounts stay under their organisation's policy.** A Team/Enterprise
   account (managed settings, remote enterprise config) is governed by the
   employer as well as the vendor; automation on such an account needs the
   organisation's approval before it is wired into shared infrastructure.
4. **Documented interfaces only.** Headless CLI, documented cross-session
   messaging, and read-only local transcripts. No private key files, no key
   injection into someone's terminal, no permission-prompt bypass.

## What a deployment may do

- Run the Node and Server for users who authenticated themselves.
- Read and display what those users' own machines report.
- Ask the provider's own client for capability data (delivery options, history)
  and pass the answer through honestly, including "read-only" and "not owned".

## What it must not do

- Accept a third party's work while executing it on the owner's subscription.
- Cache or replay provider tokens between tenants.
- Present an external delivery (Codex queue, Claude inbox) as a Pharos send with
  guaranteed execution — it is a submission, and an external process decides.
