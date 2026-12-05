---
summary: Web-independent development uses local hot reload against pharos.constpi.com; Node/Server integration development can deploy both backend components locally.
---

# Pharos web workspace

Choose the mode for the task: **Web-independent development** uses a local Web development server against the existing deployed backend; **Node/Server integration development** can deploy Server and Node together on this Mac for compilation and debugging. See [AGENTS.md — Development modes](../../AGENTS.md#development-modes) for the mode boundaries and shared runtime acceptance rules.

Requires Node.js 24+ and npm 11. Run `npm ci` and `npm run dev` from this directory, then open **http://127.0.0.1:5173**. On this Mac use Homebrew Node (`PATH=/opt/homebrew/bin:$PATH`). Vite updates the local page as source files change; frontend-only development needs no build or deployment to a Server machine. Port 5173 is fixed: startup fails if occupied. Run `npm run typecheck`, `npm test`, and `npm run build` for validation. Production hosting must provide history fallback and its own same-origin routing and security configuration.

The development watcher polls every 250 ms because native events missed agent source edits on this Mac. This trades additional file checks for reliable live styling; see [Vite watcher options](https://vite.dev/config/server-options#server-watch). The default startup command needs no extra watcher flags.

Sign in, open Settings → Account, select an accessible tenant, then open Projects to list, create, or add a machine location to a tenant Project. The machine ID and path are visible to tenant members. Registration does not verify host ownership or filesystem existence, or grant execution access. A write is confirmed only after reading it back; an uncertain request retains its original intent in memory for retry or explicit discard.

Owner Sessions use a separate read-only source. With an owner source applied and an accessible tenant selected, the Settings switch “Group connected sessions by tenant projects” is available and defaults off. It groups owner Sessions locally using tenant Project locations; it does not upload Sessions or change their ownership. Switch between Project and Machine in the Sessions tree. Stale or unknown labels mean source inventories or metadata may be incomplete, not that a Session or Project is absent. This owner source is separate from the hosted tenant workspace.

In **Web-independent development**, only Web runs in development mode. The current Vite configuration binds to loopback and proxies **all `/auth` and `/api` requests**, including API WebSockets, over HTTPS to the existing deployed Server at `https://pharos.constpi.com`. Host uses `pharos.constpi.com` and only this UI's local Origin/Referer headers are translated to that origin. Foreign origins remain unchanged for the Server to reject. Cookie sessions pass through; no credentials are embedded in Vite configuration. Sign in with an account on that Server; a local integration-Server session does not authenticate there. API writes made through this UI affect the real workspace.

In that mode, Nodes use their normal installed background services and enroll/connect to the same deployed Server (see [Node installation](../../docs/node-installation.md)). Frontend edits do not rebuild or redeploy Server/Node. Missing/offline Node data stays missing/offline; the development server never starts or installs a Node and never substitutes data. Acceptance requires actual Server presence, fresh Node inventories and telemetry, not just HTTP200.

For **Node/Server integration development**, compile and deploy the changed backend components locally and connect Node to the local Server. Web can be built and served by that Server for integration checks; the Web-independent Vite proxy above is not required for this mode. Follow [local Server setup](../../docs/deployment/server-refactor.md). Validate the running local binaries and fresh API data before a later public deployment; backend testing does not require first publishing to `pharos.constpi.com`.

To hot-reload Web against an explicitly selected integration Server, run `VITE_PHAROS_SERVER_ORIGIN=http://127.0.0.1:<server-port> PHAROS_WEB_PORT=5174 npm run dev`. Both values are non-secret configuration; use the actual Server's configured origin. The default remains `https://pharos.constpi.com` on Web port5173. Each instance rewrites only its own loopback origins, preserves foreign origins, and leaves Host/Origin checks enabled. The Add machine pairing command uses the selected development Server too. Separate worktrees and Web ports may share an existing real Node; coordinate its connector and service lifecycle with the backend owner.

The hosted Session navigation client requires the [filtered inventory and single-Session metadata contract](../../docs/api/hosted-node-sessions.md) on the selected Server. A source build or merged PR does not establish that an older deployed Server supports it. Unsupported queries fail visibly; the client does not retry them as a full inventory scan. Machine lists read one recent page, Project lists load locations when expanded, and a URL selection reads one metadata row, including archived rows. Machine detail loads subsequent pages only through Load more and sends a selected single workspace path with every page. Other table filters apply to loaded rows. Project location catalogs do not prove coverage of unknown/missing workspaces; All sessions opens the Machine view without a project filter. The optional legacy owner source still uses its separate full-inventory reader. These are metadata reads, not native history import or provider attachment.

The legacy `/owner` development proxy forwards only selected GET endpoints to `127.0.0.1:18790`, removes cookies in both directions, and forwards Authorization only when the browser supplies it. It requires a separately running Node. These loopback proxies are development configuration. Shared UI components and variants are catalogued in `src/components/ui/README.md`; the development-only `/dev-ui-reference` route shows the shared components inside the authenticated workspace.


The app uses the production workspace in both development and builds (`BUILD_PROFILE = 'production'` in `src/App.tsx`). The hosted interface uses same-origin cookie authentication; no demo data is substituted for failed requests.

| Surface | Implemented interface | Validation boundary |
| --- | --- | --- |
| Tenant Projects | List, register, add a location | Existing client and UI tests; production deployment is separate. |
| Invitations | Create, list, revoke and accept; links are shown once and fragments remain in memory | Mocked client and UI tests only; live HTTP and deployment are not yet verified. An unknown create remains locked because the current protocol cannot identify its request. |
| Hosted Channels | Channels, Threads, messages, task creation, dispatch to returned execution targets, results and review | Draft contract and mocked tests only; real Server/Node execution, HTTP integration and deployment are not yet verified. |
| Tenant Sessions and SuperAgent | Hosted workspace using Server APIs | Backend execution requires a connected Node; setting up the development proxy alone does not verify execution. |
