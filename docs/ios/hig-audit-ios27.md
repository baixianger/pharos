# Pharos iOS — HIG / SwiftUI audit (iOS 27 · iPadOS 27)

**Date:** 2026-11-29  
**Machine:** MacBook Pro (Xcode 27.2, iOS 27.2 simulators) via `DEVELOPER_DIR`  
**Sources (checked first per AGENTS.md):**

| Source | Notes |
| --- | --- |
| [HIG — Toolbars](https://developer.apple.com/design/human-interface-guidelines/toolbars) | Crowding, overflow, leading/trailing roles |
| [HIG — Menus](https://developer.apple.com/design/human-interface-guidelines/menus) | More / overflow menus, SF Symbols |
| [HIG — Accessibility](https://developer.apple.com/design/human-interface-guidelines/accessibility) | Hit targets, labels, Dynamic Type, contrast |
| [HIG — Layout](https://developer.apple.com/design/human-interface-guidelines/layout) | Safe areas, Dynamic Type reflow |
| [SwiftUI `toolbarOverflowMenu`](https://developer.apple.com/documentation/swiftui/view/toolbaroverflowmenu(content:)) | iOS 27 system overflow |
| [WWDC26 — What’s new in SwiftUI](https://developer.apple.com/videos/play/wwdc2026/269/) | `ToolbarOverflowMenu`, `visibilityPriority`, `topBarPinnedTrailing` |
| [Tech Talk — Raise the bar with iPhone Duo](https://developer.apple.com/videos/play/tech-talks/111462/) | Reserve ellipsis for system overflow |
| [WWDC26 SwiftUI guide](https://developer.apple.com/wwdc26/guides/swiftui/) | Mentions Xcode 27 agent skills |
| Local: `~/brainstorm/skills/emil-kowalski/skills/apple-design` | Web-oriented Apple motion; not iOS API source of truth |
| Local Xcode 27 | Found XCStrings translation skills under `IDEXCStringsSupport`; **no** general SwiftUI HIG agent-skill pack installed in this Xcode tree beyond that. SDK `iPhoneOS27.2` confirms `ToolbarOverflowMenu` / `topBarPinnedTrailing` / `visibilityPriority`. |

## Toolbar redesign decision (owner feedback)

**Before:** Leading sidebar + trailing `sidebar.right` + ChannelChatView sparkle + threads → three trailing controls / pill-like cluster; not native iOS 27 nav.

**After:**

- Leading: single `sidebar.left` `ToolbarItem` (system chrome / Liquid Glass).
- Trailing: **no** always-visible primary action. All secondary destinations (Threads, Super Agent, Kanban, Files, session/machine detail, show/hide detail) go in **`ToolbarOverflowMenu` on iOS 27+** (system ellipsis). Pre-27 fallback: one `Menu` labeled with `ellipsis.circle`.
- **Why zero pinned primary trailing:** HIG Toolbars / WWDC26 allow pinning one critical trailing action (e.g. Share) via `topBarPinnedTrailing`. Pharos’s trailing controls are *all* secondary panel openers of similar weight — none is a single primary content action like Compose. Pinning one (e.g. Super Agent) would re-crowd the bar and invent hierarchy the product doesn’t have. System overflow is the recommended home for that set ([toolbars](https://developer.apple.com/design/human-interface-guidelines/toolbars), [ToolbarOverflowMenu](https://developer.apple.com/documentation/swiftui/view/toolbaroverflowmenu(content:))).

## Findings

| ID | Issue | HIG / doc reference | Severity | Fix |
| --- | --- | --- | --- | --- |
| T1 | Trailing toolbar overcrowded (right drawer + Super Agent + Threads) | [Toolbars](https://developer.apple.com/design/human-interface-guidelines/toolbars) — choose items deliberately; [iPhone Duo talk](https://developer.apple.com/videos/play/tech-talks/111462/) — use system overflow, reserve ellipsis | **High** | **Fixed** — `WorkspaceOverflowToolbar` + remove `ChannelChatView` trailing group |
| T2 | Hand-composed trailing control cluster vs system toolbar | Same + Liquid Glass / system bar items | **High** | **Fixed** — native `ToolbarItem` / `ToolbarOverflowMenu` only |
| A1 | Nav list rows / sub-links lacked clear VoiceOver labels & selection traits | [Accessibility](https://developer.apple.com/design/human-interface-guidelines/accessibility) | **High** | **Fixed** — labels, values, `.isSelected` on left nav |
| A2 | Approvals banner a11y label was generic “Approvals”, not the count string | Accessibility — accurate labels | **Medium** | **Fixed** — label = banner text + hint |
| A3 | Sub-nav / composer controls under ~44×44 pt hit target | Accessibility — minimum hit targets | **Medium** | **Fixed** — `minHeight`/`minWidth` 44 on rows, sublinks, send |
| A4 | Composer send used fixed `font(.system(size: 32))` | [Layout / Dynamic Type](https://developer.apple.com/design/human-interface-guidelines/layout) | **Medium** | **Fixed** — `.font(.title)` + 44pt frame |
| A5 | No automated accessibility audit in CI/local tests | XCTest `performAccessibilityAudit` | **Medium** | **Fixed** — `PharosIOSUITests` / `AccessibilityAuditUITests` |
| A6 | Message bubbles didn’t expose sender+body as one a11y element | Accessibility | **Medium** | **Fixed** — combined label |
| A7 | XCTest contrast audit: closed drawer underlay still in a11y tree; banner white-on-orange; sender `.secondary` “nearly passed”; unread badge white-on-accent | Accessibility contrast / hit targets | **High** | **Fixed** — omit closed underlays; banner primary on tinted orange; stronger sender caption; unread uses primary on `tertiarySystemFill`; settings 44pt + contentShape |
| N1 | Custom `DualDrawerShell` instead of `NavigationSplitView` on iPad | [iPad navigation / sidebars](https://developer.apple.com/videos/play/wwdc2025/208/) | **Medium** (accepted) | **Accepted deviation** — owner dual-drawer / DSH math (plan § Navigation). Pin left on regular size class; right overlays. Revisit only if owner drops DSH parity. |
| N2 | Right panel Close was text “Close” vs standard dismiss symbol | Toolbars — prefer standard Close/Back symbols | **Medium** | **Fixed** — `xmark` + a11y label “Close” |
| L1 | Hard-coded accent blues in places vs `Color.accentColor` / semantic fills | Dark Mode + Liquid Glass tinting | **Medium** | **Partial** — composer quaternary, outgoing bubble / unread badge use `accentColor`; DSH semantic tokens kept where intentional |
| L2 | Localization still `.strings` not String Catalog | Xcode 27 String Catalog / XCStrings skills | **Medium** | **Deferred** — en + zh-Hans `.strings` remain; migrate to `.xcstrings` in a follow-up (translation skills present in Xcode, no app catalog yet) |
| L3 | No `#Preview` coverage on shell views | SwiftUI best practice | **Low** | Open — add previews next pass |
| L4 | Unit smoke test is a placeholder | Testing | **Low** | Open — expand API/DemoData tests (package already has some) |
| L5 | `toolbarMinimizeBehavior` / scroll-edge not adopted | WWDC26 toolbar minimize | **Low** | Open — adopt when chat scroll chrome is polished |
| L6 | Left drawer rows used heavy grey selection pills/cards (not ChatGPT-clean) | Owner feedback + sidebar restraint; [Lists](https://developer.apple.com/design/human-interface-guidelines/lists-and-tables) | **High** | **Fixed** — icon+text; selected = semibold / accent icon + barely-visible `quaternarySystemFill` rounded wash (no shadow/border/card); non-selected clear; bold headers; thin dividers; tiny unread; plain right/approvals lists |
| C1 | Three conversation styles needed distinct layouts | Owner feedback + refs | **High** | **Fixed** — Super Agent ChatGPT text; Channel Slack text+Threads; Session dsh-ios; shared capsule |
| C2 | Slack full-width composer vs Liquid Glass capsules | Owner decision | **High** | **Fixed** — one `ComposerView` capsule (text+send; `showsPlusMenu` hook off in v1) |
| C3 | v1 excludes attachments / @mention / quote-reply / indexing | Owner scope | **High** | **Fixed** — stripped from Channel UI + demo fixtures; Threads reply path kept |
| A8 | Slack date-style `Text(_:style:)` failed Dynamic Type audit | Accessibility / Dynamic Type | **Medium** | **Fixed** — `formatted(date:time:)` / relative FormatStyle; reaction SF Symbols |
| A9 | XCTest still flags Slack nested caption/reaction Text as “Potentially inaccessible text” / “Dynamic Type partially unsupported” despite labeled parents | XCTest `performAccessibilityAudit` heuristics | **Low** (accepted) | **Accepted** — UITest ignores those two compact descriptions; fails on contrast/hit/clip/other |

## Verification

- `xcodebuild test` — iPhone 18 Pro (iOS 27.2), iPad Pro 13-inch (M5) (iOS 27.2)
- UITest accessibility audit on iPhone 18 Pro
- Real `simctl` screenshots light + dark → `docs/ios/assets/*-{light,dark}.png`

## Follow-ups

1. String Catalog migration (`Localizable.xcstrings`) using Xcode XCStrings skills.  
2. Optional `topBarPinnedTrailing` only if product defines one true primary action.  
3. Previews + richer unit tests.  
4. Re-evaluate `NavigationSplitView` if dual-drawer requirement softens.
