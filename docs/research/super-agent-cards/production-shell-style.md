---
summary: Pharos-owned production sidebar structure + density. Product definition first; catalog/previews are references only.
date: 2026-11-29
owner: apps/web production chrome
---

# Pharos production sidebar

**This file defines Pharos’s own sidebar.** Other blocks (accounting preview, aisdkagents #123, sidebar-07) are references we studied; they do not own the structure. Changing the shell means editing this doc first, then the `production-*` components and `ProductionWorkspace`.

**Code:** `ProductionAppSidebar`, `ProductionTeamSwitcher`, `ProductionNavUser`, `App.tsx` (`ProductionWorkspace`).  
**API / route wiring catalog:** [aisdkagents-pharos-mapping.md](./aisdkagents-pharos-mapping.md) §1 (skin tips only).

---

## 1. Structure (product)

Four vertical slots, top → bottom. Order is fixed.

```
┌─────────────────────────────┐
│ 1. Brand                    │  org switcher (Settings in menu)
├─────────────────────────────┤
│ 2. Nav                      │  five peer SidebarMenu items
│                             │  Projects · Sessions · Channels
│                             │  Machines · SuperAgent
├─────────────────────────────┤
│ 3. List                     │  selected section’s list (flex-1)
├─────────────────────────────┤
│ 4. Account                  │  avatar · Sign out in menu
└─────────────────────────────┘
         border-r only
```

| # | Slot | Job | What lives here | What does **not** |
| --- | --- | --- | --- | --- |
| 1 | **Brand** | Tenant identity | Org name + switcher; **Settings** opens from this menu | Separate Settings nav row; product logo as hero |
| 2 | **Nav** | Mutually exclusive workbench | Five peer `SidebarMenuButton` rows: **Projects · Sessions · Channels · Machines · SuperAgent** | Pill / tab-group chrome; duplicate nav elsewhere |
| 3 | **List** | Context for the current section; **label = section name** | Projects · Sessions tree · Channels · Machines (Magpie/status) · SuperAgent stub | Hardcoded “Recent”; second nav |
| 4 | **Account** | Signed-in principal | Avatar, name/email; **Sign out** in menu | Org switch (Brand); Settings (Brand menu) |

### Section → List content

| Route `section` | Nav item | List shows |
| --- | --- | --- |
| `home` | Projects | Tenant projects (logical; locations + optional git remote) |
| `sessions` | Sessions | Hosted session file tree (group by machine/project) |
| `channels` | Channels | Channel list (+ thread/chat/kanban/… sub when active) |
| `machines` | Machines | Machine inventory — Magpie discovery / quotas / host status |
| `superagent` | SuperAgent | Cross-channel stub / desk nav portal |

**Project** is a tenant-owned logical entity (stable id + name), not a machine or cwd. It may bind a git remote locator and one or more `hostId + path` locations. **Machines** is first-class because Magpie inventory, account quotas, and host metrics are machine-centric — distinct from opening a session in the Sessions tree.

### Responsive

| Surface | Behavior |
| --- | --- |
| Desktop / tablet (`md+`) | Hard-edge rail; `collapsible="icon"` via rail / trigger |
| Icon collapse | Brand + Account stay; **nav icons remain** (tooltips); **List hides** |
| Phone (`<md`) | Same four slots inside Browse **Sheet**; inset is main only |

Inset title row mirrors Brand height (`h-9`), names the active section, holds `SidebarTrigger` (+ Browse on small screens). It is **not** a fifth sidebar slot.

### List shape by section

| Section | Sidebar shape |
| --- | --- |
| Projects | Flat project list (location count); select → war room in main; registration also in war room Setup / Settings |
| Sessions | **File tree** — [sidebar-file-tree](https://www.shadcn.io/blocks/sidebar-file-tree) / free twin `@shadcn/sidebar-11`. Group by machine/project via sidebar icon toggle. |
| Channels | **Flat item list**; active channel may expand Chat / Super Agent / Threads / Kanban / Files. |
| Machines | Flat machine list → detail with Magpie discovery, quotas, host status. |
| SuperAgent | Cross-channel desk navigation only; no machine tree. |

---

## 2. UI copy (hard rule)

Label-dense only: titles, control labels, status chips, short empty titles.
**No** CardDescription subtitles, helper paragraphs, or coaching/explanatory prose under sections.
Show data (or nothing). Do not narrate the UI.
**No card abuse** — flat sections/lists by default; cards only for real interactions.

See also `AGENTS.md` / `CLAUDE.md`.

## 3. Visual language (locked with structure)

### Style preset (shadcn.io Customize → Style)

| Parameter | Pharos lock | Source of truth |
| --- | --- | --- |
| **Style** | **Mira** (`base-mira`) — reduced padding / margins | `apps/web/components.json` → `"style": "base-mira"` |
| Base | `base-mira` | same |
| Font | inherit Mira / theme | theme CSS |
| Icon library | Lucide (via shadcn) | components |

Density targets match Mira compact chrome; do not invent a second density system.

### Nav items

| Token | Value |
| --- | --- |
| Row | `SidebarMenuButton` `size="sm"` `h-8` + Lucide icon + label |
| Active | `isActive` from current `section` |
| Collapse | Icon-only with `tooltip`; list slot hidden |

### Hard edges

Sidebar uses `border-r` only (no inset card chrome). Slot components stay flush with the rail.

---

## 4. Projects war room

Select project → main pane (`ProjectWarRoom`). Label-dense; no CardDescription prose; no card chrome by default.

```
Header: name · sources chips · [Settings]
Type group: Overview | Gate
```

| Surface | Content |
| --- | --- |
| Header sources | Location chips (`hostId · path`); remotes when API exists |
| Settings (dialog) | Attach path (`ProjectRegistration`); connect machine; git remotes (any URL — API pending) |
| Overview | HITL/approvals (top) → Sessions (avatars) → Channel |
| Gate | Per-machine Trace lane + worktrees/HEADs together (`GET …/worktrees?repoPath=`); commit DAG / remote progress **backend gap** |

Approvals: aggregate linked-channel task reviews, native HITL, human requests (not a gap).

## 5. Session grouping

Sessions List may switch **By machine** / **By project** via icon buttons on the Sessions label row (not a sixth peer). That only reorganizes the Sessions tree.

## 6. A11y

- Workspace nav → five `button`s in a menu (`aria-label="Workspace section"`).
- Account / org controls stay `button` / menus.

---

## 7. Change protocol

1. Edit this doc first.  
2. Mirror in `ProductionAppSidebar` + slot components + `ProductionWorkspace` (+ mobile sheet).  
3. Keep tests aligned: all five peers = `button`.
