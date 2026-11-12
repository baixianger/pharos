# PENDING — Cursor argv fixtures (expected: none, ever)

**Status: this transport cannot emit a HITL frame.**

Cursor **argv** (`agent --print --mode ask`) has no stdin request channel and no
JSON-RPC id, so it can neither deliver nor answer an agent question or
permission prompt. This is a transport limitation, not an unverified mapper:
`pharos_adapter_cursor::CursorSessionAdapter` uses the argv transport, all
capability flags are `false`, and
`provider_questions::cursor_argv_lacks_native_questions()` documents the
file-level evidence.

This directory is intentionally empty of `.json` fixtures. The replay test
asserts it stays pending and that Cursor ACP (a different transport/directory)
is not conflated with it.
