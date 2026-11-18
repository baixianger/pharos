---
summary: Native DSH Session delivery remains separate from chat publication; explicit chat replies require a typed destination, scoped capability and retry identity.
---
# Pharos DSH runtime plugin

This Pharos-owned plugin registers native DSH Sessions, reports their state,
handles launch requests and hands native transport messages to the durable DSH
inbox. DSH Web is only a container; process IDs and display names are not
provider Session identity. Third-party DSH code is unchanged.

## Native delivery

`delivery.poll → ack(injected) → agent.followup → ack(consumed)` remains the
native transport contract. Consumed means the durable inbox accepted input,
not that an assistant completed a turn. Archived Sessions reject input.
A failed followup or lost consumed acknowledgement reports failure with the
intake uncertainty retained in its detail. Existing runtime recovery marks
interrupted accepted/injected work uncertain rather than automatically replaying.

Canonical Channel/Thread delivery uses the shared chat engine and verified
owner-host Sessions service. It does not enter a separate native Runtime chat
queue. The native runtime rejects structured chat/legacy room envelopes.

## Explicit chat replies

Ordinary final Session text stays in its Session. The former automatic
final-answer relay, `thread.reply` RPC and room-name inference are retired.
Generated wake instructions use `pharos channel reply --channel ID` or
`pharos thread reply --channel PARENT --thread CHILD`, with a private token file
and original message anchor. Use those commands from a verified bound Session.

An explicit local IPC caller can use `PharosRuntimeClient.chatReply` with:

```js
await client.chatReply({
  conversation: { kind: 'thread', channelId, threadId },
  asMember: memberId,
  memberToken, // supplied privately by the authorized caller; never logged
  messageId: originalMessageId,
  text: explicitReplyText,
})
```

The Runtime advertises `chat-reply-v2` and forwards to the shared authenticated
HTTP service. It never auto-enrolls a member or opens a fallback chat database.
Both IDs, exact scope, current binding capability and Agent author are checked
there. Supply an original `messageId` or explicit `idempotencyKey`; retries
must reuse the same scope, identity and payload. There is no implicit retry or
newest-message inference. Transport errors leave the outcome unconfirmed.
Nonlocal capability transport remains unsupported.

## Driver capabilities

Native driver registration advertises `message.send`, `session.observe`,
`session.create`, `delivery.poll` and `session-inbox-v1`. The inbox contract
replaces the former `mesh.reply-once-v1` marker and means durable native input
intake, not automatic chat publication. Runtime inspection reports
`replyCapable: false`; exact DSH binding admission checks native inbox support.
An explicit chat reply requires its own current scoped member capability.

## Install and verification

Install this package in the selected DSH profile, then apply `cordis.patch.yml`:

```sh
dsh plugin --profile web add file:/absolute/path/to/dsh-plugin-pharos
```

There are no runtime dependencies. Run `npm test` in this directory. Tests
exercise native handoff/failure/archive behavior, explicit typed replies over
an owned local socket, input rejection before socket access, and a complete
claimed native turn that must not automatically publish its assistant text.
These tests do not establish a real provider or cross-host acceptance pass.
