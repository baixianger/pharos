# PENDING — MCP elicitation golden fixtures

**Status: mapper only; no captured MCP elicitation frame.**

MCP form elicitation is mapped from the JSON-Schema shape
(`requestedSchema.properties`) in `provider_questions::questions_from_json_schema`,
but no MCP `elicitation/create` frame was captured in this workspace. MCP form
mode must never request secrets (URL mode is required for credentials), so a
secret fixture is not expected. This directory intentionally has **no `.json`
fixture**; the replay test skips it and does not fake a capture.

A future capture should add `<cli-version>/{question-single,question-multi,question-free}.json`
plus a `manifest.json`, then bless `docs/providers/CAPABILITIES.md`.
