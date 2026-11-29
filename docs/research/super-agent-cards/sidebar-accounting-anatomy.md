---
summary: Accounting sidebar preview anatomy (Desktop / Tablet / Phone). Style tokens and hard-edge rules live in production-shell-style.md.
date: 2026-11-29
source: https://www.shadcn.io/blocks/sidebar-accounting-app (Base UI preview)
---

# Accounting sidebar anatomy

Studied via Ego Lite against the Base UI preview (`react-preview/...&stage`) plus true phone metrics (`390×844`).

**Pharos sidebar is defined in [production-shell-style.md](./production-shell-style.md).** This note is only the accounting-preview observation; it does not own Pharos slots.

## Shared chrome (all widths)

| Slot | Content |
| --- | --- |
| `sidebar-header` | Team: glyph + title + subtitle (`Copperledger` / `Cardew Joinery`) |
| Content top | Segment group of **3** radios (`FY` / `Q3` / `Sep`) under a `Period` label |
| Content body | Labeled groups; each row = icon + name + trailing meta (badge / figure) |
| `sidebar-footer` | User: avatar + name + role |

## Breakpoints

- **Desktop / Tablet (`md+`)**: peer sidebar `hidden md:block`, ~256px rail; inset holds register; `Toggle Sidebar` collapses to icons.
- **Phone (`<md`)**: rail hidden; first paint is inset only; same header/tabs/groups/footer open in a **Sheet** from `Toggle Sidebar`.

Site toolbar Desktop/Tablet/Phone did not resize the preview iframe in practice; phone behavior confirmed by device metrics on the stage URL.

## Pharos mapping

| Reference | Pharos skeleton |
| --- | --- |
| Period `FY / Q3 / Sep` | Flat pill: `Projects / Sessions / Channels / Machines / SuperAgent` |
| Account groups under period | List slot for the selected peer |
| Team header / user footer | Org switcher / account menu |
| Phone sheet | Existing mobile Browse / Sidebar sheet |
