# PENDING — Antigravity (agy) golden fixtures

**Status: no real captured frame; question elicitation stays gated off.**

The only evidenced agy HITL path is the ACP `session/request_permission` approval
(inferred from the ACP v1 spec plus agy's ACP page, not captured). There is **no
captured agy question frame at all**; the old `session/elicitation` name was
invented, and the real ACP method would be `elicitation/create` (REPORT §3.3).
The mapper therefore returns `None` for agy questions and advertises
`questions.* = false`; `agy_question_elicitation_is_gated_not_shipped` locks
that gate.

This directory intentionally has **no `.json` fixture**; the replay test skips
it and does not fake a capture. Questions stay gated until a real agy frame is
captured on `agy 1.5.3` and added here.
