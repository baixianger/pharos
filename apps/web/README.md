---
summary: The web workspace includes tenant Projects, invitations and a hosted Channel task interface; hosted HTTP integration and deployment remain unverified.
---

# Pharos web workspace

Requires Node.js 24 and npm 11. Run `npm ci` and `npm run dev` from this directory, then open the printed address. Run `npm run typecheck`, `npm test`, and `npm run build` for validation. Production hosting must provide history fallback and its own same-origin routing and security configuration.

Sign in, open Settings → Account, select an accessible tenant, then open Projects to list, create, or add a machine location to a tenant Project. The machine ID and path are visible to tenant members. Registration does not verify host ownership or filesystem existence, or grant execution access. A write is confirmed only after reading it back; an uncertain request retains its original intent in memory for retry or explicit discard.

Owner Sessions use a separate read-only source. With an owner source applied and an accessible tenant selected, the Settings switch “Group connected sessions by tenant projects” is available and defaults off. It groups owner Sessions locally using tenant Project locations; it does not upload Sessions or change their ownership. Switch between Project and Machine in the Sessions tree. Stale or unknown labels mean source inventories or metadata may be incomplete, not that a Session or Project is absent. This owner source is separate from the hosted tenant workspace.

For local development, Vite proxies identity and tenant Project requests to `127.0.0.1:38767`; the identity host must trust `http://127.0.0.1:5173`. The `/owner` development proxy forwards only selected GET endpoints to `127.0.0.1:18790`, removes cookies in both directions, and forwards Authorization only when the browser supplies it. The loopback proxies are not production configuration. Shared UI components and variants are catalogued in `src/components/ui/README.md`; adapted sign-in and settings flows live in `src/features/`.

To develop the production HostedWorkspace UI without a live identity host, set `VITE_PHAROS_HOSTED_FIXTURE` to `empty` (signed in, empty lists) or `populated` (Ada / Personal / engineering channel, threads, messages, sessions). Example: `VITE_PHAROS_PROFILE=production VITE_PHAROS_HOSTED_FIXTURE=populated npm run dev -- --port 5179`. DEV-only JSON fixtures; they do not prove real Server behavior. Agentation still mounts in Vite DEV with a production profile (`import.meta.env.DEV`); use Copy notes for handoff (see `docs/handoff.md` Phase 0). Production builds omit Agentation.

For a production frontend build set `VITE_PHAROS_PROFILE=production` at build time. This non-secret flag makes sign-in the default and hides public signup. The hosted interface uses same-origin cookie authentication; no demo data is substituted for failed requests.

| Surface | Implemented interface | Validation boundary |
| --- | --- | --- |
| Tenant Projects | List, register, add a location | Existing client and UI tests; production deployment is separate. |
| Invitations | Create, list, revoke and accept; links are shown once and fragments remain in memory | Mocked client and UI tests only; live HTTP and deployment are not yet verified. An unknown create remains locked because the current protocol cannot identify its request. |
| Hosted Channels | Channels, Threads, messages, task creation, dispatch to returned execution targets, results and review | Draft contract and mocked tests only; real Server/Node execution, HTTP integration and deployment are not yet verified. |
| Tenant Sessions and SuperAgent | Unavailable | The separate development owner Session view does not establish tenant Session support. |

Without this flag the development profile retains the Demo and loopback owner tools.
