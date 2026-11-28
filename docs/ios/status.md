# Pharos iOS — Status

Last updated: 2026-11-28

## Done

- [x] Read AGENTS.md vendor/source-first rule, GLOSSARY, ADRs 0017/0019/0021, CLIENT-API, OpenAPI summaries, legacy `ios/PharosMobile`, `Sources/PharosClientKit`, DSH reference at `.tmp/reference/dsh-ios/`
- [x] Checked apple/swift-openapi-generator **1.14.4** docs (`namingStrategy: idiomatic`, types+client)
- [x] Wrote `docs/ios/plan.md`
- [x] Wrote `docs/ios/api-requests.md` (typed-schema gaps for other Cursor)
- [x] Wrote `docs/ios/ATTRIBUTION.md` (DSH MIT notice)

## In progress

- [ ] Scaffold `apps/ios/` (XcodeGen + PharosAPI OpenAPI package + sync script)

## Blocked / waiting on other Cursor

| Need | Why | Priority |
| --- | --- | --- |
| Typed response schemas for Node ops used by v1 (sessions list, approvals, channel/thread messages on Node surface) | Spec has ~16/151 typed; cannot invent DTOs | **P0** |
| Confirm live local Server/Node base URL + that it is OK to hit from this client | Live testing policy; until then DemoData only | P1 |
| Super Agent `status` + `compact` routes (ADR-0021 sketch) | Compact button is UI stub until these exist | P2 |

## Need from other Cursor

See `docs/ios/api-requests.md` for concrete endpoint/schema requests.
