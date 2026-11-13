<!-- Provenance: this is the 2026-11-13 sessions-UI checklist, copied verbatim from the
     right-panel research evidence root
     /workspace/tmp/pharos-dsh-right-panel-2026-11-13/REQUIREMENTS.md
     (user decisions 2026-11-12..13, Europe/Copenhagen). Do not edit here without updating
     that research source. -->

# Pharos requirements checklist (user decisions, 2026-11-12 to 2026-11-13, Europe/Copenhagen)

Every worker (dsh, agy, others) must check its output against EVERY item below.
A deliverable is not done until each relevant item is marked DONE with evidence (a commit, file path+line, or screenshot), or marked N/A with a reason.
Never accept "done" without evidence. agy in particular has claimed completion falsely before.

## 0. Working rules
- R0.1 Research and coding run on box dsh `--profile pharos-team` (OpenCode Go deepseek-v4.1-flash). Pharos (the PM agent) only briefs, supervises and verifies.
- R0.2 agy (box, Gemini only, about 21% weekly quota left) gets only bounded, simple chunks. Brief it with detailed checklists and require a machine-checkable output. Script-check and spot-check its work, and have dsh cross-check it.
- R0.3 No guessing. Every claim needs evidence: a docs URL, a schema, source path+line, or a live wire frame or screenshot. Prefer live captures. Anything not proven is marked "unverified".
- R0.4 Never launch DeepSeek Harness.app or desktop-host cli.js on the user's Macs. Never touch the user's dsh login, :3080, 8787, or the mini keychain.
- R0.5 Gates must be green: fmt, clippy -D warnings, cargo test, swift build, ArchitectureBoundary, ClientKit, npm, node-web, and a clean tree. Commit per phase. No merge or push without the user's OK.
- R0.6 Clean layering: domain types in core (pharos-protocol), provider ingestion in adapters, HTTP in the web server crate, no UI logic in core, and ArchitectureBoundary respected.
- R0.7 Clean build artifacts (target/, temporary captures) after each phase on both the mini worktree and the box. Never delete user data.

## 1. HITL (done; keep it from regressing)
- R1.1 Union (superset) contract with per-provider capability flags. Unsupported options are hidden, never faked: no allow-always for dsh, and secret input only where the provider supports it.
- R1.2 Question kinds: single, multi, free text, secret, and forms, plus approvals. Questions are a separate domain from approvals.
- R1.3 Maintain docs/providers/CAPABILITIES.md (generated, with a drift test). Golden fixtures go under pharos-hitl/tests/fixtures/providers/<provider>/<version>/. The live regression suite fails on a CLI version bump.
- R1.4 Live status at 15a6774/1ac1b5f: dsh has all 6 kinds; Codex has approval and single question; cursor-acp has approval. agy is blocked by quota; Claude has no CLI.

## 2. Sessions tab: center and right panes
- R2.1 The left sidebar stays Pharos's own structure. Under the Sessions tab, the CENTER and RIGHT panes must be visually IDENTICAL to dsh (pixel-level). This is visual parity, not feature parity.
- R2.2 Features show per provider capability. Hide what a provider lacks, and Pharos does the API and data conversion.
- R2.3 Adopt React (18, matching dsh). Reuse dsh's open-source frontend (MIT: React 18 + Lexical + CSS Modules + Cordis plugins, dsh-client-ui-* packages) directly rather than re-implementing it. Keep the license and attribution in a THIRD_PARTY notice. The build output must still land in webui/ and the byte-identical Sources/Pharos/Resources/WebCanvas, and Swift must still load it.
- R2.4 Fine-grained message rendering identical to dsh: tool calls (collapsed and expanded, per-tool renderers for bash, read, edit, diff, search, ...), thinking blocks, streaming states, errors and status lines. Fix what TurnOutcome currently drops at the adapter boundary (commands, diffs, images, usage, cost, model, MCP, subagents).
- R2.5 Right panel as a union of everything any provider offers. Priority order:
  1. a terminal attached to the session (with security limits),
  2. the project directory and file tree,
  3. git info: worktree path, branch, and dirty/ahead/behind state,
  4. artifacts: changed files and diffs, images and screenshots, reports, plans,
  5. everything else: plans, todos, goal, context and token usage, cost, model, MCP servers, subagents.
- R2.6 Already fixed and to be kept: the empty-hero shows only for a truly empty session; the docked composer has an 8px bottom pad (as in dsh); a Safe/YOLO mode control instead of "Configuration unavailable"; a clean approval card (tool name, one-line reason, expandable command).
- R2.7 Every UI change is verified with light and true-dark side-by-sides against real dsh.

## 3. New session and session discovery
- R3.1 New-session flow: pick a machine (mini, Air, box via the mesh), then an agent (only those installed and logged in on that host, with capability flags), then a directory (browse, recent, worktrees with git branch). Study dsh's new-session flow.
- R3.2 Session discovery across ALL agents on a machine. Learn from the open-source project **magpie** (https://github.com/yetone/magpie, MIT, clone on the box at `evidence/magpie/yetone-magpie`, commit `235ed22eb1b3670e9a7bdc424b02031040e07cb6`). The user first said "migpie"; that spelling is wrong. Cover Codex, Claude, Cursor, dsh, agy and OpenCode (and any other agent magpie actually supports) with source path+line evidence from that clone, and compare with Pharos's current discovery. Redo REPORT §12 against this repo (do not leave the old "not found" verdict).

## 4. Sidebar
- R4.1 Remove the Projects tab: first only HIDE the Projects UI behind a default-off flag (backend, routes and data untouched). Remove the code gradually later.
- R4.2 Add a "Hosts" tab next to Sessions and Threads. It shows each machine's online status, its installed and logged-in agents, and its sessions, plus a quick new-session on that host.
- R4.3 Keep the sidebar structure but polish the details to dsh's level: icon button size, stroke, hit area, spacing and alignment on one consistent grid; session row actions for delete and archive (hover actions, menu, confirm, archived list). Add backend archive and delete support where it is missing, with evidence of per-provider support.

## 5. Concepts (not scheduled)
- C5.1 "Main Bot" could become a pluggable supervisor, such as a Grok Bot or a super-agent like the dsh-superagent experiment.

## 6. Earlier research to reuse (read before starting)
- HITL research: mini ~/personal/pharos-evidence/2026-11-12_hitl-research/REPORT.md (box copy: /workspace/tmp/pharos-hitl-research-2026-11-12/REPORT.md).
- Real dsh captures (DOM, protocol, screenshots): box /workspace/tmp/pharos-web-dshstyle-r4-2026-11-12/dsh-real/ and /workspace/pharos/2026-11-12_dsh-real/.
- Pharos live screenshots r5, r6 and r7: box /workspace/tmp/pharos-web-dshstyle-r4-2026-11-12/pharos-live-r{5,6,7}/.
- Right-panel research in progress: this directory (drafts/, matrix/, SUPERVISOR-GAPS.md, screenshots/dsh-web/).
- Provider capability table: docs/providers/CAPABILITIES.md and live-evidence.json on branch rust/web-session-dshstyle.
