# Attribution

## Pocket Dolphin · DSH iOS (design reference)

The Pharos iOS UI look, navigation patterns, chat bubbles, composer, approval/question cards, sidebar behavior, semantic color tokens, and **session transcript blocks** (reasoning disclosure, tool-call cards, activity-style grouping) are **re-implemented** after studying the owner's earlier DeepSeek Harness iOS client:

- **Source copy:** `.tmp/reference/dsh-ios/` (read-only)
- **Upstream:** `codex/recovered-ios-design` @ `60d2360` (see `SOURCE.txt` in that tree)
- **License:** MIT License, Copyright (c) 2026 ImPai — full text in `.tmp/reference/dsh-ios/LICENSE`

Pharos does **not** import DSH wire/RPC client code (`DshClient`). Only design/interaction patterns are reused under the MIT terms (include copyright notice in substantial portions; this file and the app About/Settings notice satisfy that for the iOS client tree).

Pharos product identity remains **© 2026 Pai**, bundle id `me.pai.pharos.ios`.
