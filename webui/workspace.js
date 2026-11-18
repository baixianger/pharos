(() => {
  const root = document.getElementById("grok-ui-mockup");
  const $ = selector => root.querySelector(selector);
  const $$ = selector => [...root.querySelectorAll(selector)];
  const app = $(".gb-app");
  const transcript = $("#chat-stream");
  const composer = $(".gb-composer");
  const input = composer.querySelector("textarea");
  const menu = $(".gb-composer-menu");
  const search = $("#roster-search");
  const overflow = $("#channel-overflow");
  const avatar = window.pharosAvatars;
  const avatarMounts = new Map();
  const drafts = new Map();
  const chatTargetDrafts = new Map();
  const draftRevisions = new Map();
  const pendingSubmissions = new Map();
  const sessionQueues = new Map();
  const attachmentDrafts = new Map();
  const fileInput = $("#session-files");
  const attachmentList = $(".gb-attachments");
  const attachmentError = $(".gb-attachment-error");
  let fileSelectionSession = null;
  let state;
  let detailTab = "details";
  let isSteering = false;
  let pendingPermission = null;
  let lastStopEscape = 0;
  let channelBindingDraft = { sessionId: "", nickname: "" };
  let overflowAnchor;
  let overflowTimer;
  let openSessionMenuId = null;
  let mkdirNameInput = null;
  let repoPathInput = null;
  let baseBranchInput = null;
  let branchNameInput = null;
  let permissionPresetSelect = null;
  let newChannelTitleInput = null;
  let gitCommitMessage = "";
  const superAgentObjectives = new Map();
  const superAgentBudgets = new Map();
  const pendingSuperAgentRequests = new Map();
  function superAgentObjectiveFor(id = state?.selection) { return superAgentObjectives.get(id) ?? ''; }
  function superAgentBudgetFor(id = state?.selection) { return superAgentBudgets.get(id) ?? 6; }
  let kanbanCardTitle = "";

  function refreshChannelBindingButton() {
    const button = $('[data-action=bindChannelSession]');
    if (!button) return;
    const name = channelBindingDraft.nickname.trim();
    button.disabled = !!state.channelBindingInFlight || !(state.channelBindingCandidates ?? []).some(item => item.sessionId === channelBindingDraft.sessionId) ||
      !/^[A-Za-z0-9_@.-]{1,40}$/.test(name) || name === "human" || name === "tester";
  }

  function el(tag, className = "", text) {
    const element = document.createElement(tag);
    element.className = className;
    if (text != null) element.textContent = text;
    return element;
  }

  function command(name, payload = {}) {
    const captured = state?.tab === 'channels' && payload.tab !== 'sessions'
      ? { conversation: state.conversation, ...payload } : payload;
    window.pharosTransport.dispatch(name, captured);
  }

  // The Rust transport reports the Session adapter's real capability flags;
  // the native WebKit bridge (which has no `capabilities` key) keeps the
  // long-standing agent-based fallback. Never offer an upload the server will reject.
  function attachmentsAllowed() {
    if (state.capabilities && typeof state.capabilities === "object") return state.capabilities.attachments === true;
    return state.detail?.agent === "dsh" || state.supportsTextAttachments;
  }

  function stableHash(text) {
    let hash = 2166136261;
    for (const char of text) hash = Math.imul(hash ^ char.codePointAt(0), 16777619);
    return hash >>> 0;
  }

  function identity(seed) {
    const hash = stableHash(seed);
    const colors = avatar.seedColors ?? Object.keys(avatar.colors);
    return { shape: avatar.shapes[hash % avatar.shapes.length], color: colors[(hash >>> 8) % colors.length] };
  }

  function mount(host, identity, size, seed, playing = false, activity = "idle") {
    const settings = { ...identity, size, seed, playing, state: activity, theme: state.theme };
    const key = JSON.stringify(settings);
    const previous = avatarMounts.get(host);
    if (previous?.key === key) return;
    if (previous?.seed === seed) {
      previous.mount.update(settings);
      previous.key = key;
      return;
    }
    previous?.mount.detach();
    avatarMounts.set(host, { key, seed, mount: avatar.mount(host, settings) });
  }

  function detachChildren(parent) {
    for (const [host, value] of avatarMounts) {
      if (parent.contains(host)) {
        value.mount.detach();
        avatarMounts.delete(host);
      }
    }
  }

  function hideOverflow() {
    clearTimeout(overflowTimer);
    if (!overflowAnchor) return;
    overflowAnchor.setAttribute("aria-expanded", "false");
    overflowAnchor = null;
    overflow.hidden = true;
    detachChildren(overflow);
    overflow.replaceChildren();
  }

  function scheduleOverflowClose() {
    clearTimeout(overflowTimer);
    overflowTimer = setTimeout(hideOverflow, 160);
  }

  function showOverflow(anchor, members) {
    clearTimeout(overflowTimer);
    if (overflowAnchor === anchor) return;
    hideOverflow();
    overflowAnchor = anchor;
    anchor.setAttribute("aria-expanded", "true");
    overflow.hidden = false;
    overflow.append(el("div", "channel-overflow-heading", members.length + " more " + (members.length === 1 ? "member" : "members")));
    const list = el("ul", "channel-overflow-list");
    overflow.append(list);
    members.forEach((member, index) => {
      const item = el("li", "channel-overflow-item");
      item.style.setProperty("--member-delay", Math.min(index, 10) * 32 + "ms");
      list.append(item);
      item.append(memberAvatar(member, 25), el("span", "", member.name));
    });
    const anchorRect = anchor.getBoundingClientRect();
    const panel = overflow.getBoundingClientRect();
    overflow.style.left = Math.max(8, Math.min(anchorRect.right + 9, innerWidth - panel.width - 8)) + "px";
    overflow.style.top = Math.max(8, Math.min(anchorRect.top - 6, innerHeight - panel.height - 8)) + "px";
  }

  function memberAvatar(member, size) {
    const host = el("span", "gb-avatar channel-member-avatar");
    host.style.setProperty("--member-size", size + "px");
    host.title = member.name;
    host.setAttribute("aria-hidden", "true");
    mount(host, member.identity, size, member.id);
    return host;
  }

  function channelRow(button, copy, members) {
    const group = el("div", "channel-roster-row");
    group.classList.toggle("selected", button.classList.contains("selected"));
    const grid = el("span", "channel-member-grid");
    grid.dataset.count = Math.min(members.length, 4);
    grid.setAttribute("aria-hidden", "true");
    for (const member of members.slice(0, members.length > 4 ? 3 : 4)) grid.append(memberAvatar(member, 17));
    if (members.length > 4) grid.append(el("span", "channel-grid-overflow", "…"));
    button.append(grid, copy);
    const stack = el("div", "channel-member-stack");
    stack.setAttribute("role", "group");
    stack.setAttribute("aria-label", "Members: " + members.map(member => member.name).join(", "));
    const overlap = members.length <= 4 ? "-6px" : Math.max(-16, Math.round(-6 - (members.length - 4) * 1.8)) + "px";
    stack.style.setProperty("--stack-overlap", overlap);
    const items = [];
    members.forEach((member, index) => {
      const item = memberAvatar(member, 24);
      item.dataset.memberIndex = String(index);
      items.push(item);
      stack.append(item);
    });
    const spreadAt = event => {
      if (items.length <= 1) return;
      const rect = stack.getBoundingClientRect();
      const ratio = rect.width > 0 ? Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width)) : 0.5;
      const focus = ratio * Math.max(0, items.length - 1);
      stack.classList.add("is-spreading");
      stack.dataset.activeMember = members[Math.round(focus)]?.name ?? "";
      items.forEach((item, index) => {
        const dist = index - focus;
        const spread = Math.abs(dist) < 0.01 ? 0 : Math.sign(dist) * Math.min(Math.abs(dist) * 6, 18);
        const scale = Math.max(0.88, 1.18 - Math.abs(dist) * 0.14);
        item.style.setProperty("--member-shift", spread.toFixed(1) + "px");
        item.style.setProperty("--member-scale", scale.toFixed(3));
        item.style.zIndex = String(100 - Math.round(Math.abs(dist) * 10));
      });
    };
    const clearSpread = () => {
      stack.classList.remove("is-spreading");
      delete stack.dataset.activeMember;
      for (const item of items) {
        item.style.removeProperty("--member-shift");
        item.style.removeProperty("--member-scale");
        item.style.removeProperty("z-index");
      }
    };
    stack.addEventListener("pointerenter", spreadAt);
    stack.addEventListener("pointermove", spreadAt);
    stack.addEventListener("pointerleave", clearSpread);
    group.append(button, stack);
    return group;
  }

  function applyIdentity() {
    const palette = avatar.palette(state.identity.color, state.theme);
    root.style.setProperty("--gb-accent", palette.primary);
    root.style.setProperty("--gb-user-bubble", palette.bubble);
    const darkNeutral = state.theme === "dark" && ["black", "gray"].includes(state.identity.color);
    root.style.setProperty("--gb-on-accent", darkNeutral ? "#161616" : "#ffffff");
    root.style.setProperty("--gb-on-bubble", "#ffffff");
    // The reference uses one persistent animation stream per avatar role.
    mount($("#main-avatar"), { shape: "circle", color: "purple" }, 60, "ui-mark-0", true);
    const activity = state.activity ?? "idle";
    mount($(".gb-chat-pill .gb-avatar"), state.identity, 30, "ui-mark-5", activity !== "idle", activity);
    const profile = $(".gb-profile .gb-avatar");
    if (!app.classList.contains("gb-no-details")) mount(profile, state.identity, 64, "ui-mark-6", true, activity);
    else if (avatarMounts.has(profile)) {
      avatarMounts.get(profile).mount.detach();
      avatarMounts.delete(profile);
    }
  }

  function lifecycleCap(verb) {
    const lc = state?.capabilities?.lifecycle;
    if (!lc || typeof lc !== "object") {
      return verb === "delete" ? state?.capabilities?.delete !== false : true;
    }
    const entry = lc[verb];
    if (entry && typeof entry === "object" && "supported" in entry) return entry.supported === true;
    const legacyKey = "can" + verb[0].toUpperCase() + verb.slice(1);
    if (legacyKey in lc) return lc[legacyKey] === true;
    return verb !== "delete";
  }

  function hideSessionRowMenu() {
    openSessionMenuId = null;
    const rowMenu = $("#session-row-menu");
    if (!rowMenu) return;
    rowMenu.hidden = true;
    rowMenu.replaceChildren();
  }

  function openSessionRowMenu(anchor, row) {
    const rowMenu = $("#session-row-menu");
    if (!rowMenu) return;
    if (openSessionMenuId === row.id && !rowMenu.hidden) {
      hideSessionRowMenu();
      return;
    }
    openSessionMenuId = row.id;
    rowMenu.replaceChildren();

    const toggleItem = el("button", "gb-menuitem", row.archived ? "Restore session" : "Archive session");
    toggleItem.type = "button";
    toggleItem.setAttribute("role", "menuitem");
    toggleItem.dataset.action = row.archived ? "restoreSession" : "archiveSession";
    toggleItem.dataset.sessionId = row.id;
    toggleItem.dataset.sessionTitle = row.title;
    toggleItem.disabled = row.archived ? !lifecycleCap("restore") : !lifecycleCap("archive");

    const divider = el("hr", "gb-menu-divider");
    divider.setAttribute("role", "separator");

    const deleteItem = el("button", "gb-menuitem is-destructive", "Delete session…");
    deleteItem.type = "button";
    deleteItem.classList.add("is-destructive");
    deleteItem.setAttribute("role", "menuitem");
    deleteItem.dataset.action = "promptDeleteSession";
    deleteItem.dataset.sessionId = row.id;
    deleteItem.dataset.sessionTitle = row.title;
    deleteItem.disabled = !lifecycleCap("delete");

    rowMenu.append(toggleItem, divider, deleteItem);
    rowMenu.hidden = false;
    const rect = anchor?.getBoundingClientRect?.();
    if (rect) {
      rowMenu.style.left = Math.max(8, Math.min(rect.right - 160, innerWidth - 180)) + "px";
      rowMenu.style.top = Math.max(8, Math.min(rect.bottom + 4, innerHeight - 130)) + "px";
    }
  }

  function renderSidebar() {
    const sidebarControls = $("#session-sidebar-controls");
    if (sidebarControls) sidebarControls.hidden = state.tab !== "sessions";
    for (const filterValue of ["active", "archived", "all"]) {
      const filterBtn = $("#session-archive-filter [data-filter=" + filterValue + "]");
      if (filterBtn) filterBtn.setAttribute("aria-pressed", String((state.sessionArchiveFilter ?? "active") === filterValue));
    }
    const channelControls = $("#channel-sidebar-controls");
    if (channelControls) channelControls.hidden = state.tab !== "channels";
    const list = $(".gb-bot-list");
    hideOverflow();
    hideSessionRowMenu();
    detachChildren(list);
    list.replaceChildren();
    for (const row of state.rows) {
      if (!row.title.toLowerCase().includes(search.value.trim().toLowerCase())) continue;
      const selected = row.id === state.selection;
      const button = el("button", "gb-bot" + (selected ? " selected" : ""));
      button.type = "button";
      button.dataset.select = row.id;
      if (row.conversation) button.dataset.conversation = JSON.stringify(row.conversation);
      button.setAttribute("aria-label", row.title);
      button.setAttribute("aria-current", String(selected));
      const host = el("span", "gb-avatar");
      const copy = el("span", "gb-bot-copy");
      copy.append(el("span", "", row.title));
      if (row.subtitle) copy.append(el("span", "gb-muted gb-small", row.subtitle));
      if (state.tab === 'channels') {
        if (row.unreadCount) copy.append(el('span', 'gb-unread-count', String(row.unreadCount)));
        if (row.conversation?.kind === 'thread') {
          button.classList.add('gb-chat-child');
          if (row.status === 'archived') copy.append(el('span', 'gb-archived-badge', 'Archived'));
          button.append(copy); list.append(button);
        } else {
          const group = channelRow(button, copy, row.members ?? []);
          if (row.conversation && row.childCount > 0) {
            const toggle = el('button', 'gb-icon gb-channel-toggle', (state.collapsedChannels ?? []).includes(row.conversation.channelId) ? '›' : '⌄');
            toggle.type = 'button'; toggle.dataset.action = 'toggleChannel'; toggle.dataset.channelId = row.conversation.channelId;
            toggle.setAttribute('aria-label', 'Toggle Threads in ' + row.title);
            toggle.setAttribute('aria-expanded', String(!(state.collapsedChannels ?? []).includes(row.conversation.channelId)));
            group.prepend(toggle);
          }
          list.append(group);
        }
        continue;
      }
      if (state.tab === "sessions") {
        if (row.archived) copy.append(el("span", "gb-archived-badge", "Archived"));
        button.append(host, copy);
        const wrapper = el("div", "session-roster-row" + (selected ? " selected" : ""));
        const actions = el("div", "session-row-actions");
        if (row.archived || lifecycleCap("archive")) {
          const quick = el("button", "gb-icon session-row-action", row.archived ? "↺" : "⊟");
          quick.type = "button";
          quick.dataset.action = row.archived ? "restoreSession" : "archiveSession";
          quick.dataset.sessionId = row.id;
          quick.dataset.sessionTitle = row.title;
          quick.setAttribute("aria-label", row.archived ? "Restore session" : "Archive session");
          quick.disabled = row.archived ? !lifecycleCap("restore") : !lifecycleCap("archive");
          actions.append(quick);
        }
        const more = el("button", "gb-icon session-row-action", "⋯");
        more.type = "button";
        more.dataset.action = "sessionRowMenu";
        more.dataset.sessionId = row.id;
        more.dataset.sessionTitle = row.title;
        more.setAttribute("aria-label", "Session actions");
        actions.append(more);
        wrapper.append(button, actions);
        list.append(wrapper);
        mount(host, row.identity, 36, row.id);
        continue;
      }
      button.append(host, copy);
      list.append(button);
      mount(host, row.identity, 36, row.id);
    }
    for (const button of $$("[data-tab]")) button.setAttribute("aria-selected", String(button.dataset.tab === state.tab));
  }

  function paragraphs(text) {
    return text.split(/\n\n+/).map(part => {
      const paragraph = el("p", "gb-message-text");
      for (const word of part.split(/(@[\w.-]+)/)) {
        paragraph.append(word.startsWith("@") ? el("strong", "gb-inline-code", word) : document.createTextNode(word));
      }
      return paragraph;
    });
  }

  function compactResetCountdown(resetsAt) {
    if (!resetsAt) return "";
    const diffMs = new Date(resetsAt).getTime() - Date.now();
    if (!Number.isFinite(diffMs) || diffMs <= 0) return "00m";
    const mins = Math.floor(diffMs / 60000);
    if (mins < 60) return String(mins).padStart(2, "0") + "m";
    const hours = Math.floor(mins / 60);
    if (hours < 24) return String(hours).padStart(2, "0") + "h";
    const days = Math.floor(hours / 24);
    return String(days).padStart(2, "0") + "d";
  }

  function providerStatusLabel(status) {
    switch (status) {
      case "connected": return "Connected";
      case "not_logged_in": return "Not signed in";
      case "not_installed": return "Not installed";
      case "stale": return "Store unreadable";
      case "unreachable": return "Offline";
      default: return status || "Unknown";
    }
  }

  function provenanceLabel(provenance) {
    switch (provenance) {
      case "both": return "LIVE + DISCOVERED";
      case "discovered": return "DISCOVERED";
      case "live": return "LIVE";
      default: return "";
    }
  }

  function renderProject() {
    const content = $("#project-stream");
    content.replaceChildren();

    if (state.machineInventoryStale) {
      const providers = Array.isArray(state.machineStaleProviders) && state.machineStaleProviders.length
        ? state.machineStaleProviders.join(", ")
        : "local store";
      content.append(el("div", "gb-machine-stale-banner", "Some session stores could not be read (" + providers + ") · showing last known inventory."));
    }

    const hwHeader = el("div", "gb-machine-hw-header");
    hwHeader.append(el("div", "gb-settings-label", "Hardware"));
    const refreshHwBtn = el("button", "gb-button", state.machineUsageRefreshing ? "Refreshing…" : "Refresh");
    refreshHwBtn.type = "button";
    refreshHwBtn.dataset.action = "refreshMachineUsage";
    refreshHwBtn.disabled = !!state.machineUsageRefreshing;
    hwHeader.append(refreshHwBtn);
    content.append(hwHeader);

    const metrics = state.machineUsage?.systemMetrics ?? null;
    const hwGrid = el("div", "gb-machine-hw-grid");
    const hwItems = [
      { label: "CPU", pct: metrics?.cpuPercent, detail: null },
      { label: "GPU", pct: metrics?.gpuPercent, detail: null },
      {
        label: "Memory",
        pct: metrics?.memoryPercent,
        detail: formatHwBytes(metrics?.memoryUsedBytes, metrics?.memoryTotalBytes)
      },
      {
        label: "Disk",
        pct: metrics?.diskPercent,
        detail: formatHwBytes(metrics?.diskUsedBytes, metrics?.diskTotalBytes)
      }
    ];
    for (const item of hwItems) {
      const card = el("div", "gb-machine-hw-card");
      card.dataset.metric = item.label.toLowerCase();
      card.append(el("span", "gb-machine-hw-label", item.label));
      const pctText = typeof item.pct === "number" && Number.isFinite(item.pct)
        ? Math.round(item.pct) + "%"
        : "Unavailable";
      card.append(el("span", "gb-machine-hw-value", pctText));
      if (item.detail) card.append(el("span", "gb-machine-hw-detail", item.detail));
      hwGrid.append(card);
    }
    content.append(hwGrid);

    const providers = Array.isArray(state.machineUsage?.providers) ? state.machineUsage.providers : [];
    if (providers.length) {
      content.append(el("div", "gb-settings-label", "Platform usage"));
      const grid = el("div", "gb-machine-usage-grid");
      for (const provider of providers) {
        const card = el("div", "gb-machine-provider-card");
        card.dataset.providerId = provider.id || "";
        card.dataset.status = provider.status || "unknown";

        const header = el("div", "gb-machine-provider-header");
        const titleWrap = el("div", "gb-machine-provider-title");
        titleWrap.append(el("strong", "", provider.name || provider.id || "Agent"));
        if (provider.accountLabel || provider.plan) {
          titleWrap.append(el("span", "gb-muted gb-small", provider.accountLabel || provider.plan));
        }
        const statusPill = el("span", "gb-machine-status-pill is-" + (provider.status || "unknown"), providerStatusLabel(provider.status));
        header.append(titleWrap, statusPill);
        card.append(header);

        for (const win of Array.isArray(provider.windows) ? provider.windows : []) {
          const pct = typeof win.usedPercent === "number" && Number.isFinite(win.usedPercent)
            ? Math.max(0, Math.min(100, win.usedPercent)) : null;
          const level = pct >= 85 ? "danger" : pct >= 60 ? "warn" : "ok";
          const row = el("div", "gb-machine-quota-row");
          const label = el("span", "gb-machine-quota-label", win.group ? `${win.group} ${win.label}` : (win.label || "Usage"));
          const track = el("div", "gb-machine-quota-bar");
          const fill = el("div", "gb-machine-quota-fill is-" + level);
          fill.style.width = `${pct ?? 0}%`;
          track.append(fill);
          const pctText = el("span", "gb-machine-quota-pct", pct === null ? "Unavailable" : `${Math.round(pct)}%`);
          const resetText = el("span", "gb-machine-quota-reset", compactResetCountdown(win.resetsAt));
          row.append(label, track, pctText, resetText);
          card.append(row);
        }

        const foot = el("div", "gb-machine-provider-foot gb-muted gb-small");
        const count = Number(provider.sessionCount ?? 0);
        const tokenLabel = Number(provider.tokensUsed) > 0 ? ` · ${Number(provider.tokensUsed).toLocaleString()} tok` : "";
        foot.textContent = provider.error
          ? provider.error
          : `${count} ${count === 1 ? "session" : "sessions"}${tokenLabel}`;
        card.append(foot);
        grid.append(card);
      }
      content.append(grid);
    }

    const headerRow = el("div", "gb-machine-sessions-header");
    headerRow.append(el("div", "gb-settings-label", "Sessions on this machine"));
    const filterBar = el("div", "gb-machine-filter-bar");
    const activeFilter = state.machineSessionFilter || "all";
    for (const [filterKey, filterLabel] of [["all", "All"], ["live", "Live"], ["discovered", "Discovered"]]) {
      const btn = el("button", "gb-pill-filter");
      btn.type = "button";
      btn.dataset.action = "setMachineSessionFilter";
      btn.dataset.filter = filterKey;
      btn.setAttribute("aria-pressed", String(activeFilter === filterKey));
      btn.textContent = filterLabel;
      filterBar.append(btn);
    }
    headerRow.append(filterBar);
    content.append(headerRow);

    if (state.machineResumeHint) {
      const hint = el("div", "gb-machine-resume-hint");
      hint.append(el("span", "gb-small", "Resume command: "), el("code", "gb-inline-code", state.machineResumeHint));
      content.append(hint);
    }

    if (!state.projectInventoryLoaded) {
      content.append(el("div", "gb-muted gb-small", "Loading session inventory…"));
      return;
    }

    const allSessions = state.projectSessions ?? [];
    const filteredSessions = allSessions.filter(session => {
      if (activeFilter === "live") return session.provenance !== "discovered";
      if (activeFilter === "discovered") return session.provenance === "discovered" || session.provenance === "both";
      return true;
    });

    const list = el("div", "gb-settings-group");
    for (const session of filteredSessions) {
      const button = el("button", "gb-project-session");
      button.type = "button";
      button.dataset.action = "open-project-session";
      button.dataset.sessionId = session.sessionId;
      button.dataset.provenance = session.provenance || "live";
      if (session.resumeCommand) button.dataset.resumeCommand = session.resumeCommand;

      const left = el("div", "gb-project-session-main");
      left.append(el("span", "gb-project-session-title", session.title));
      const statusText = session.inventoryStale ? "inventory unavailable · last known" : String(session.status || "idle").replaceAll("_", " ");
      const meta = (session.agentType || "agent").toUpperCase()
        + " · " + (session.machineId || "local")
        + (session.connectionRoute ? " · " + session.connectionRoute.toUpperCase() : "")
        + " · " + statusText
        + (session.workspacePath ? " · " + session.workspacePath : "");
      left.append(el("span", "gb-muted gb-small", meta));

      const right = el("div", "gb-project-session-badges");
      const provText = provenanceLabel(session.provenance);
      if (provText) {
        right.append(el("span", "gb-provenance-badge is-" + session.provenance, provText));
      }
      if (session.resumeCommand) {
        right.append(el("code", "gb-inline-code gb-small", session.resumeCommand));
      }
      button.append(left, right);
      list.append(button);
    }
    content.append(list.childElementCount ? list : el("div", "gb-muted gb-small", "No sessions discovered on this machine"));
  }

  function formatHwBytes(used, total) {
    if (typeof used !== "number" || typeof total !== "number" || total <= 0) return null;
    const gb = 1024 * 1024 * 1024;
    return (used / gb).toFixed(1) + " / " + (total / gb).toFixed(1) + " GB";
  }

  const KANBAN_COLUMNS = [
    { key: "backlog", label: "Backlog" },
    { key: "in_progress", label: "In Progress" },
    { key: "blocked", label: "Blocked" },
    { key: "review", label: "Review" },
    { key: "done", label: "Done" }
  ];

  function renderChannel(reset) {
    const pinned = transcript.scrollHeight - transcript.scrollTop - transcript.clientHeight < 70;
    detachChildren(transcript);
    transcript.replaceChildren();
    const kanbanCards = Array.isArray(state.channelKanbanCards) ? state.channelKanbanCards : [];
    if (kanbanCards.length) {
      const strip = el("div", "gb-kanban-strip");
      for (const col of KANBAN_COLUMNS) {
        const cards = kanbanCards.filter(card => card.status === col.key);
        if (!cards.length) continue;
        const colEl = el("div", "gb-kanban-col");
        colEl.dataset.column = col.key;
        colEl.append(el("div", "gb-kanban-col-title", col.label));
        for (const card of cards) {
          const cardEl = el("div", "gb-kanban-card");
          cardEl.dataset.cardId = card.cardId;
          cardEl.dataset.status = card.status;
          cardEl.append(el("div", "gb-kanban-card-title", card.title));
          if (card.assigneeMemberId) cardEl.append(el("span", "gb-kanban-owner", card.assigneeMemberId));
          if (card.status === "blocked" && card.blockerReason) {
            cardEl.append(el("div", "gb-kanban-blocker", card.blockerReason));
          }
          const controls = el("div", "gb-kanban-card-controls");
          const select = el("select", "gb-select");
          select.dataset.action = "kanbanCardStatus";
          select.dataset.cardId = card.cardId;
          for (const opt of KANBAN_COLUMNS) {
            const option = el("option", "", opt.label);
            option.value = opt.key;
            option.selected = opt.key === card.status;
            select.append(option);
          }
          const del = el("button", "gb-kanban-del", "×");
          del.type = "button";
          del.dataset.action = "deleteKanbanCard";
          del.dataset.cardId = card.cardId;
          del.setAttribute("aria-label", "Delete card");
          controls.append(select, del);
          cardEl.append(controls);
          colEl.append(cardEl);
        }
        strip.append(colEl);
      }
      if (strip.children.length) transcript.append(strip);
    }
    let previousDate;
    for (const message of state.messages) {
      const date = new Date(message.timestamp);
      const dateKey = date.toDateString();
      if (dateKey !== previousDate) {
        const label = dateKey === new Date().toDateString() ? "Today" : date.toLocaleDateString(undefined, { month: "short", day: "numeric" });
        transcript.append(el("div", "gb-timestamp", label + ", " + date.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" })));
        previousDate = dateKey;
      }
      const isUser = message.senderId === "human";
      const bubble = el("div", "gb-message" + (isUser ? " user" : ""));
      if (!isUser) {
        const author = el("div", "gb-message-author");
        const host = el("span", "gb-avatar");
        const member = state.members.find(member => member.name === message.senderName || member.name === message.senderId || member.id === message.senderId);
        author.append(host, el("span", "", message.senderName));
        if (member?.agent) author.append(el("span", "gb-inline-code", member.agent.toUpperCase()));
        bubble.append(author);
        const seed = message.senderAvatarSeed ?? member?.sessionId ?? member?.avatarSeed ?? message.senderId;
        mount(host, member?.identity ?? identity(seed), 22, seed);
      }
      if (message.replyTo) {
        const quote = el("div", "gb-reply");
        quote.dataset.messageId = message.replyTo.messageId;
        quote.append(el("span", "gb-reply-author", message.replyTo.senderName),
                     el("span", "gb-reply-preview", message.replyTo.preview));
        bubble.append(quote);
      }
      bubble.append(...paragraphs(message.text));
      for (const attachment of message.attachments ?? []) bubble.append(el("span", "gb-inline-code gb-attachment", attachment.filename));
      if (isUser) {
        const receipts = { stored: "Saved", pending: "Pending", delivered: "Delivered", consumed: "Consumed", unverifiedFallback: "Unverified", deliveryUncertain: "Delivery uncertain — check before retrying", deliveryRejected: "Delivery blocked — agent identity is ambiguous", deliveryMixed: "Some deliveries blocked or uncertain — check before retrying" };
        const receipt = el("span", "gb-receipt", receipts[message.receipt]);
        bubble.append(receipt);
      }
      transcript.append(bubble);
    }
    if (!state.messages.length) transcript.append(el("div", "gb-timestamp", "No messages yet"));
    if (reset || pinned) transcript.scrollTop = transcript.scrollHeight;
  }

  function settingsRow(label, value) {
    const row = el("div", "gb-setting-row");
    row.append(el("span", "", label), el("span", "gb-muted gb-small", value));
    return row;
  }

  function renderDetails() {
    const content = $(".gb-detail-content");
    detachChildren(content);
    content.replaceChildren();
    for (const tab of $$("[data-detail]")) tab.classList.toggle("active", tab.dataset.detail === detailTab);
    const blocks = state.turns.flatMap(turn => turn.steps.flatMap(step => step.blocks.map(block => block.kind)));
    if (detailTab === "library") {
      const attachments = [...blocks.flatMap(block => block.attachment ? [block.attachment] : []), ...state.messages.flatMap(message => message.attachments)];
      content.append(el("div", "gb-settings-label", "Files"));
      const list = el("div", "gb-library");
      const unique = new Map(attachments.map(file => [file.id, file]));
      // Session attachments already accepted by the Rust attachment store
      // (loaded from GET /api/v1/sessions/{id}/attachments when the adapter
      // advertises attachment support).
      for (const file of state.attachments ?? []) {
        if (file?.attachmentId) unique.set("session:" + file.attachmentId, { filename: file.filename, mimeType: file.contentType });
      }
      for (const { filePatch } of blocks) {
        if (filePatch) unique.set("patch:" + filePatch.path, { filename: filePatch.path, mimeType: "File change" });
      }
      for (const file of unique.values()) {
        const row = el("div", "gb-library-item");
        row.append(el("span", "", file.filename), el("span", "gb-muted gb-small", file.mimeType));
        list.append(row);
      }
      content.append(unique.size ? list : el("div", "gb-muted gb-small", "No conversation files"));
      return;
    }
    if (detailTab === "computer") {
      if (state.tab === "sessions" && state.detail?.host) {
        const screen = el("div", "gb-vnc-preview");
        screen.dataset.vncHost = state.detail.host;
        screen.append(el("span", "", "Remote screen"), el("span", "gb-muted gb-small", "VNC preview unavailable"));
        const host = el("div", "gb-settings-group");
        host.append(settingsRow("Computer", state.detail.host));
        content.append(el("div", "gb-settings-label", "Computer"), host, screen);
      }
      content.append(el("div", "gb-settings-label", "Terminal output"));
      const log = blocks.filter(block => block.terminalCommand).map(({ terminalCommand: tool }) =>
        ["$ " + tool.command, tool.stdout, tool.stderr].filter(Boolean).join("\n"));
      const live = state.tools.find(tool => tool.name === "Terminal output");
      if (live) log.push(live.text);
      content.append(log.length ? el("pre", "gb-terminal", log.join("\n\n")) : el("div", "gb-muted gb-small", "Disconnected · no terminal output"));
      return;
    }
    if (state.tab === "channels") {
      const agentCount = (state.members ?? []).filter(member => member.id !== "human").length;
      const channelTypeLabel = agentCount <= 1 ? "1-on-1 Channel" : "Group Channel · " + state.members.length + " members";
      const summaryGroup = el("div", "gb-settings-group");
      summaryGroup.append(settingsRow("Type", channelTypeLabel));
      const members = el("div", "gb-settings-group");
      for (const member of state.members) {
        const status = (member.status || (member.id === "human" ? "online" : "unknown")).replaceAll("_", " ");
        const labelNode = el("span", "gb-channel-member-row");
        labelNode.append(memberAvatar({
          id: member.id,
          name: member.name || member.id,
          identity: member.id === "human" ? state.identity : (member.identity ?? identity(member.avatarSeed || member.id))
        }, 20), el("span", "", member.name || member.id));
        const row = el("div", "gb-setting-row");
        const roleLabel = member.agent ? member.agent.toUpperCase() : "MEMBER";
        const hostLabel = member.machine || (member.id === "human" ? "local" : "unbound");
        row.append(labelNode, el("span", "gb-muted gb-small", roleLabel + " · " + hostLabel + " · " + status));
        members.append(row);
      }
      content.append(el("div", "gb-settings-label", "Channel"), summaryGroup,
        el("div", "gb-settings-label", "Members"),
        state.members.length ? members : el("div", "gb-muted gb-small", "No channel members"));
      if (state.canBindChannelSession) {
        content.append(el("div", "gb-settings-label gb-channel-binding-label", state.conversation?.kind === "thread" ? "Bind Thread Session" : "Add Session"));
        const candidates = state.channelBindingCandidates ?? [];
        if (!candidates.length) {
          content.append(el("div", "gb-muted gb-small", "No available Sessions"));
        } else {
          const group = el("div", "gb-settings-group gb-channel-binding");
          const select = el("select", "gb-select");
          select.dataset.action = "channelBindingSession";
          select.setAttribute("aria-label", "Session to add");
          const placeholder = el("option", "", "Choose a Session…");
          placeholder.value = ""; select.append(placeholder);
          for (const candidate of candidates) {
            const option = el("option", "", candidate.agentType.toUpperCase() + " · " + candidate.title + " · @" + (candidate.machineId || "local") + " · " + candidate.sessionId);
            option.value = candidate.sessionId; select.append(option);
          }
          select.value = channelBindingDraft.sessionId;
          const child = state.conversation?.kind === 'thread';
          const name = el(child ? 'select' : 'input', 'gb-select');
          name.dataset.action = 'channelBindingNickname';
          name.setAttribute('aria-label', child ? 'Channel member' : 'Member name');
          if (child) {
            const placeholder = el('option', '', 'Choose a Channel member…'); placeholder.value = ''; name.append(placeholder);
            for (const member of (state.chatRecipients ?? []).filter(member => member.id !== 'human')) {
              const option = el('option', '', member.name || member.id); option.value = member.id; name.append(option);
            }
          } else {
            name.type = 'text'; name.placeholder = 'Member name (e.g. coder@mini)'; name.maxLength = 40;
          }
          name.value = channelBindingDraft.nickname;
          const add = el("button", "gb-button", state.channelBindingInFlight ? "Binding…" : "Bind Session");
          add.type = "button"; add.dataset.action = "bindChannelSession";
          group.append(select, name, add); content.append(group);
          refreshChannelBindingButton();
        }
      }
      if (state.selection) {
        content.append(el("div", "gb-settings-label", "SuperAgent"));
        const saGroup = el("div", "gb-settings-group");
        const objInput = el("input", "gb-input");
        objInput.type = "text";
        objInput.placeholder = "SuperAgent objective…";
        objInput.dataset.action = "superAgentObjective";
        objInput.value = superAgentObjectiveFor();
        const roundsSelect = el("select", "gb-select");
        roundsSelect.dataset.action = "superAgentLimit";
        roundsSelect.setAttribute("aria-label", "Automatic delivery limit");
        for (const r of [1, 2, 3, 4, 5, 6]) {
          const opt = el("option", "", `${r} automatic ${r === 1 ? "delivery" : "deliveries"}`);
          opt.value = String(r);
          opt.selected = r === superAgentBudgetFor();
          roundsSelect.append(opt);
        }
        const dispatchBtn = el("button", "gb-button", state.channelSuperAgentInFlight ? "Dispatching…" : "Dispatch");
        dispatchBtn.type = "button";
        dispatchBtn.dataset.action = "dispatchSuperAgent";
        dispatchBtn.disabled = !!state.channelSuperAgentInFlight || !superAgentObjectiveFor().trim() || !state.chatSuperAgent?.memberId;
        const coordinator = el('select', 'gb-select');
        coordinator.dataset.action = 'setChatCoordinator'; coordinator.setAttribute('aria-label', 'Coordinator');
        const none = el('option', '', state.chatSuperAgent ? 'None' : 'Unavailable'); none.value = ''; coordinator.append(none);
        for (const member of state.members.filter(member => member.id !== 'human' && member.sessionId)) {
          const option = el('option', '', member.name || member.id); option.value = member.id; coordinator.append(option);
        }
        coordinator.value = state.chatSuperAgent?.memberId || '';
        coordinator.disabled = !state.chatSuperAgent || state.chatThread?.status === 'archived';
        saGroup.append(coordinator, objInput, roundsSelect, dispatchBtn);
        content.append(saGroup);

        content.append(el("div", "gb-settings-label", "Kanban"));
        const kbGroup = el("div", "gb-settings-group");
        const kbInput = el("input", "gb-input");
        kbInput.type = "text";
        kbInput.placeholder = "New Kanban card…";
        kbInput.dataset.action = "kanbanCardTitle";
        kbInput.value = kanbanCardTitle;
        const addCardBtn = el("button", "gb-button", "Add Card");
        addCardBtn.type = "button";
        addCardBtn.dataset.action = "createKanbanCard";
        addCardBtn.disabled = !kanbanCardTitle.trim();
        kbGroup.append(kbInput, addCardBtn);
        content.append(kbGroup);

        content.append(el("div", "gb-settings-label", "Join"));
        const joinGroup = el("div", "gb-settings-group");
        const copyBtn = el("button", "gb-button", "Copy Join Prompt");
        copyBtn.type = "button";
        copyBtn.dataset.action = "copyChannelJoinPrompt";
        joinGroup.append(copyBtn);
        if (state.channelJoinPrompt) {
          const preview = el("code", "gb-join-prompt", state.channelJoinPrompt);
          joinGroup.append(preview);
        }
        content.append(joinGroup);
      }
      return;
    }
    const detail = state.detail;
    if (!detail) return;
    const configuration = el("div", "gb-settings-group");
    if (state.tab === "sessions") {
      const profile = el("div", "gb-settings-group");
      profile.append(settingsRow("Agent", detail.agent.toUpperCase()), settingsRow("Computer", detail.host));
      if (detail.status) profile.append(settingsRow("Status", detail.status.replaceAll("_", " ")));
      if (detail.sessionID) profile.append(settingsRow("Session ID", detail.sessionID));
      if (detail.workspace) profile.append(settingsRow("Workspace", detail.workspace));
      content.append(el("div", "gb-settings-label", "Session profile"), profile);
      const modelRow = el("label", "gb-setting-row");
      const select = el("select", "gb-select");
      select.dataset.action = "model";
      select.disabled = !detail.models.length;
      if (!detail.model) {
        const unknown = el("option", "", "Unknown");
        unknown.value = "";
        unknown.disabled = true;
        select.append(unknown);
      }
      for (const model of detail.models) {
        const option = el("option", "", model);
        option.value = model;
        select.append(option);
      }
      select.value = detail.model;
      modelRow.append(el("span", "", "Model"), select);
      const modeRow = el("label", "gb-setting-row");
      const toggle = el("input", "gb-toggle");
      toggle.type = "checkbox";
      toggle.checked = detail.mode === "yolo";
      toggle.dataset.action = "mode";
      modeRow.append(el("span", "", "Autonomous execution"), toggle);
      if (!detail.mode) {
        toggle.indeterminate = true;
        toggle.disabled = true;
        toggle.title = "Current mode unknown";
      }
      if (!["agy", "dsh"].includes(detail.agent.toLowerCase())) configuration.append(modelRow, modeRow);
    }
    if (state.tab !== "sessions" && detail.workspace) configuration.append(settingsRow("Workspace", detail.workspace));
    if (configuration.childElementCount) content.append(el("div", "gb-settings-label", "Configuration"), configuration);
    if (state.tab === "sessions") {
      const lifecycle = el("div", "gb-setting-row");
      for (const [action, label] of [["stop", "Stop"], ["revive", "Revive"]]) {
        const button = el("button", "gb-button", label);
        button.type = "button";
        button.dataset.action = action;
        // The Rust transport surfaces the adapter's capabilities: an operation it
        // does not advertise stays disabled instead of faking success. The native
        // bridge keeps its previously-configured fallback.
        button.disabled = state.capabilities ? state.capabilities[action] !== true : !detail.models.length;
        lifecycle.append(button);
      }
      content.append(lifecycle);
      const git = state.sessionGitStatus;
      if (git?.isGitRepo) {
        const gitGroup = el("div", "gb-settings-group");
        const syncSuffix = [git.ahead ? `↑${git.ahead}` : "", git.behind ? `↓${git.behind}` : ""].filter(Boolean).join(" ");
        gitGroup.append(settingsRow("Branch", (git.branch || "detached") + (syncSuffix ? " · " + syncSuffix : "")));
        const dirtyCount = (git.stagedCount || 0) + (git.modifiedCount || 0) + (git.untrackedCount || 0);
        gitGroup.append(settingsRow("Changes", git.dirty ? `${dirtyCount} dirty` : "Clean"));
        const commitInput = el("input", "gb-select gb-git-commit-input");
        commitInput.type = "text";
        commitInput.placeholder = "Commit message…";
        commitInput.value = gitCommitMessage;
        commitInput.dataset.action = "gitCommitMessage";
        commitInput.setAttribute("aria-label", "Commit message");
        const gitActions = el("div", "gb-git-actions");
        const commitBtn = el("button", "gb-button", "Commit");
        commitBtn.type = "button";
        commitBtn.dataset.action = "commitSessionGit";
        commitBtn.disabled = !git.dirty || !gitCommitMessage.trim();
        const pushBtn = el("button", "gb-button", "Push");
        pushBtn.type = "button";
        pushBtn.dataset.action = "pushSessionGit";
        const prBtn = el("button", "gb-button", "Create PR");
        prBtn.type = "button";
        prBtn.dataset.action = "createSessionPr";
        gitActions.append(commitBtn, pushBtn, prBtn);
        if (git.isLinkedWorktree) {
          const cleanBtn = el("button", "gb-button", "Clean Worktree");
          cleanBtn.type = "button";
          cleanBtn.dataset.action = "deleteSessionWorktree";
          cleanBtn.disabled = !!git.dirty;
          if (git.dirty) cleanBtn.title = "Commit or discard changes before cleaning worktree";
          gitActions.append(cleanBtn);
        }
        gitGroup.append(commitInput, gitActions);
        const res = state.sessionGitResult;
        if (res) {
          const notice = el("div", "gb-git-result");
          if (res.kind === "commit") {
            notice.textContent = `Committed ${res.commitSha || ""} on ${res.branch || ""}`.trim();
          } else if (res.kind === "push") {
            notice.textContent = `Pushed ${res.branch || ""} to ${res.remote || "origin"}`.trim();
          } else if (res.kind === "pr") {
            const href = res.url || res.compareUrl;
            if (href) {
              const link = el("a", "", res.created ? "Open PR" : "Open Compare URL");
              link.href = href;
              link.target = "_blank";
              link.rel = "noopener noreferrer";
              notice.append(link);
            } else {
              notice.textContent = res.detail || "PR ready";
            }
          } else if (res.kind === "worktree") {
            notice.textContent = `Removed worktree ${res.removedPath || ""}`.trim();
          }
          if (notice.childElementCount || notice.textContent) gitGroup.append(notice);
        }
        content.append(el("div", "gb-settings-label", "Git & Worktree"), gitGroup);
      }
    }
  }

  function renderEditor() {
    const shapes = $(".gb-editor-shapes");
    detachChildren(shapes);
    shapes.replaceChildren();
    for (const shape of avatar.shapes) {
      const button = el("button", "gb-shape-choice");
      button.dataset.shape = shape;
      button.setAttribute("aria-label", shape + " avatar");
      button.setAttribute("aria-pressed", String(shape === state.identity.shape));
      const host = el("span", "gb-avatar");
      button.append(host);
      shapes.append(button);
      mount(host, { shape, color: state.identity.color }, 36, shape);
    }
    const colors = $(".gb-editor-colors");
    colors.replaceChildren();
    for (const [name, palette] of Object.entries(avatar.colors)) {
      const button = el("button", "gb-color");
      button.dataset.color = name;
      button.style.background = palette[state.theme];
      button.setAttribute("aria-label", name);
      button.setAttribute("aria-pressed", String(name === state.identity.color));
      colors.append(button);
    }
  }

  function closeEditor() {
    const editor = $(".gb-avatar-editor");
    editor.hidden = true;
    detachChildren(editor);
  }

  function openDetails(open) {
    app.classList.toggle("gb-no-details", !open);
    $(".gb-chat-pill").setAttribute("aria-expanded", String(open));
    if (open) renderDetails();
    else closeEditor();
    applyIdentity();
  }

  function renderSessionConfiguration() {
    const container = $("#session-config-controls");
    container.replaceChildren();
    const configs = state.tab === "sessions" ? (state.sessionConfiguration ?? []) : [];
    for (const config of configs) {
      if (config.type === "status") { container.append(el("span", "gb-session-config-notice", config.name || "Configuration unavailable")); continue; }
      if (config.type !== "select" || typeof config.id !== "string" || !Array.isArray(config.options)) continue;
      const label = el("label", "gb-session-config");
      label.append(el("span", "", (config.name || config.id) + (config.readOnly ? " · view only" : "")));
      const select = el("select", "gb-select");
      select.dataset.action = "sessionConfig";
      select.dataset.configId = config.id;
      select.disabled = state.configurationInFlight === true || config.readOnly === true;
      if (config.description) { select.title = config.description; label.title = config.description; }
      const appendOptions = (items, target) => {
        for (const item of items) {
          if (typeof item.value === "string") {
            const option = el("option", "", item.name || item.value); option.value = item.value; option.disabled = item.disabled === true; if (item.description) option.title = item.description; target.append(option);
          } else if (Array.isArray(item.options)) {
            const group = el("optgroup"); group.label = item.name || item.group || "Options"; appendOptions(item.options, group); target.append(group);
          }
        }
      };
      appendOptions(config.options, select);
      if (!select.options.length || ![...select.options].some(option => option.value === config.currentValue)) {
        const unknown = el("option", "", "Unavailable"); unknown.value = ""; unknown.disabled = true; select.prepend(unknown); select.value = "";
      } else select.value = config.currentValue;
      if (![...select.options].some(option => !option.disabled && !option.parentElement.disabled)) select.disabled = true;
      label.append(select); container.append(label);
      if (config.notice) container.append(el("span", "gb-session-config-notice", config.notice));
    }
    container.hidden = !container.childElementCount;
  }


  function queuedFor(id) {
    if (!id) return [];
    if (!sessionQueues.has(id)) sessionQueues.set(id, []);
    return sessionQueues.get(id);
  }

  function renderSessionQueue() {
    const id = state?.tab === "sessions" ? state.selection : null;
    const items = id ? queuedFor(id).map(item => ({ id: item.id, text: item.text, state: item.state || "pending" })) : [];
    window.pharosAPI?.setQueue?.(items, { running: state?.activity === "working" });
  }

  function dispatchSessionSend(id, text, files, steering, queueItemId = null) {
    const requestID = crypto.randomUUID();
    pendingSubmissions.set(id, { requestID, text, files: files ?? [], queueItemId, revision: draftRevisions.get("sessions:" + id) ?? 0 });
    command("send", { id, tab: "sessions", text, steer: !!steering, requestID, files: files ?? [] });
  }

  function flushQueue(id) {
    if (!id || !state || state.tab !== "sessions") return;
    if (state.activity === "working" || state.approval || pendingSubmissions.has(id)) return;
    const serverItems = Array.isArray(state.sessionQueue) ? state.sessionQueue : null;
    if (serverItems && serverItems.length) {
      command("drainSessionQueue", { id });
      return;
    }
    const items = queuedFor(id);
    if (!items.length) return;
    const item = items[0];
    dispatchSessionSend(id, item.text, item.files ?? [], false, item.id);
  }

  function onQueueAction(detail) {
    const id = state?.selection;
    if (state?.tab !== "sessions" || !id || !detail) return;
    const items = queuedFor(id);
    const index = items.findIndex(item => item.id === detail.id);
    if (index === -1) return;
    const serverBacked = Array.isArray(state.sessionQueue) && state.sessionQueue.some(q => (q.id || q.itemId) === detail.id);
    if (serverBacked && items[index].state === "uncertain" && (detail.action === "retry" || detail.action === "discard")) {
      command("reconcileSessionQueueItem", { id, itemId: detail.id, resolution: detail.action });
      return;
    }
    if (serverBacked && items[index].state && items[index].state !== "pending") return;
    if (detail.action === "remove") {
      items.splice(index, 1);
      if (serverBacked) command("deleteSessionQueueItem", { id, itemId: detail.id });
    } else if (detail.action === "moveUp") {
      if (index === 0) return;
      [items[index - 1], items[index]] = [items[index], items[index - 1]];
      if (serverBacked) command("updateSessionQueueItem", { id, itemId: detail.id, action: "moveUp" });
    } else if (detail.action === "moveDown") {
      if (index >= items.length - 1) return;
      [items[index], items[index + 1]] = [items[index + 1], items[index]];
      if (serverBacked) command("updateSessionQueueItem", { id, itemId: detail.id, action: "moveDown" });
    } else if (detail.action === "edit") {
      const text = String(detail.text ?? "").trim();
      if (!text) return;
      items[index] = { ...items[index], text };
      if (serverBacked) command("updateSessionQueueItem", { id, itemId: detail.id, text });
    } else if (detail.action === "steer") {
      // A durable item cannot be sent and deleted in separate operations:
      // the server queue worker could claim it between those requests.
      if (serverBacked) return;
      if (state.activity !== "working") return;
      if (pendingSubmissions.has(id)) return;
      const item = items[index];
      dispatchSessionSend(id, item.text, item.files ?? [], true, item.id);
    }
    renderSessionQueue();
  }

  function renderChatRecipients() {
    const container = $('#chat-targets');
    if (!container) return;
    container.replaceChildren();
    const targets = state?.tab === 'channels' ? chatTargetDrafts.get(state.selection) ?? [] : [];
    for (const id of targets) {
      const member = (state.chatRecipients ?? state.members ?? []).find(member => member.id === id);
      const remove = el('button', 'gb-chat-recipient', (member?.name || id) + ' ×');
      remove.type = 'button'; remove.dataset.action = 'removeChatRecipient'; remove.dataset.memberId = id;
      remove.setAttribute('aria-label', 'Remove recipient ' + (member?.name || id));
      container.append(remove);
    }
    container.hidden = !targets.length;
  }
  function renderChatControls() {
    const container = $('#chat-controls');
    if (!container) return;
    container.replaceChildren();
    container.hidden = state?.tab !== 'channels' || !state.conversation;
    if (container.hidden) return;
    const create = el('button', 'gb-button', 'New Thread');
    create.type = 'button'; create.dataset.action = 'openNewThreadModal'; container.append(create);
    if (state.conversation.kind !== 'thread') return;
    const assignee = el('select', 'gb-select');
    assignee.dataset.action = 'assignThread'; assignee.setAttribute('aria-label', 'Thread assignee');
    const empty = el('option', '', 'Unassigned'); empty.value = ''; assignee.append(empty);
    for (const member of (state.members ?? []).filter(member => member.id !== 'human' && member.sessionId)) {
      const option = el('option', '', member.name || member.id); option.value = member.id; assignee.append(option);
    }
    assignee.value = state.chatThread?.defaultAssigneeMemberId || '';
    assignee.disabled = state.chatThread?.status === 'archived'; container.append(assignee);
    const archived = state.chatThread?.status === 'archived';
    const toggle = el('button', 'gb-button', archived ? 'Reopen' : 'Archive');
    toggle.type = 'button'; toggle.dataset.action = archived ? 'reopenThread' : 'archiveThread'; container.append(toggle);
  }

  function resizeComposer() {
    const send = composer.querySelector("button[type=submit]");
    const sessionPane = state?.tab === "sessions";
    const working = sessionPane && state.activity === "working";
    const canStop = working && state.capabilities?.stop === true;
    const stop = composer.querySelector(".dsh-composer-stop");
    if (stop) {
      stop.hidden = !canStop;
      stop.disabled = !canStop;
    }
    send.hidden = false;
    send.disabled = input.disabled || (!input.value.trim() && !(attachmentDrafts.get(state.selection)?.length));
    input.style.height = "";
    const hero = sessionPane && document.querySelector(".gb-chat")?.classList.contains("is-hero");
    const floor = sessionPane ? (hero ? 52 : 36) : 34;
    const expanded = input.scrollHeight > floor + 1 || input.value.includes("\n");
    composer.classList.toggle("is-expanded", expanded);
    const cap = sessionPane ? 336 : 120;
    if (expanded) input.style.height = Math.min(input.scrollHeight, cap) + "px";
  }

  function renderAttachments() {
    const files = state.tab === "sessions" ? attachmentDrafts.get(state.selection) ?? [] : [];
    attachmentList.replaceChildren();
    files.forEach((file, index) => {
      const item = el("button", "gb-attachment", file.name + " ×");
      item.type = "button"; item.dataset.action = "remove-attachment"; item.dataset.index = String(index);
      item.setAttribute("aria-label", "Remove " + file.name); attachmentList.append(item);
    });
    attachmentList.hidden = files.length === 0;
  }
  function showAttachmentError(message) {
    attachmentError.textContent = message;
    attachmentError.hidden = !message;
  }

  function setMenu(open) {
    menu.hidden = !open;
    composer.querySelector("[data-action=composer-menu]").setAttribute("aria-expanded", String(open));
    menu.replaceChildren();
    if (!open) return;
    if (state.tab === "sessions") {
      if (attachmentsAllowed()) {
        const attach = el("button", "gb-menuitem", state.detail?.agent === "dsh" ? "Add files…" : "Add text files…");
        attach.type = "button"; attach.dataset.action = "attach-files"; menu.append(attach);
      }
      const button = el("button", "gb-menuitem", isSteering ? "Queue prompt" : "Steer current turn");
      button.dataset.action = "steering";
      menu.append(button);
    } else {
      for (const member of (state.chatRecipients ?? state.members).filter(member => member.id !== 'human')) {
        const button = el("button", "gb-menuitem", "@" + member.name);
        button.dataset.mention = member.id;
        menu.append(button);
      }
      if (!state.members.length) menu.append(el("div", "gb-menuitem gb-muted", "No channel members"));
    }
  }

  // A selected Session with any content must keep the normal transcript layout,
  // even when no turn has been recorded yet. A live dsh session can ask a
  // question (or report a goal/todo/approval) before its first turn lands; that
  // is not an empty session. Pure so it can be unit-tested without CSS.
  function sessionHasContent(current) {
    if (!current) return false;
    return !!(
      current.turns?.length ||
      current.streamingText ||
      current.reasoningText ||
      current.tools?.length ||
      current.question ||
      current.pendingQuestions?.length ||
      current.answeredQuestions?.length ||
      current.approval ||
      current.pendingApprovals?.length ||
      current.answeredApprovals?.length ||
      current.todos?.length ||
      current.goal ||
      current.messages?.length
    );
  }

  // The empty-state hero ("New session", `.is-hero`, centered composer) is only
  // for a selected Session with truly nothing to show. No selection never gets
  // the hero: that is the "no conversation" path.
  function sessionIsHero(current, sessionPane) {
    return !!sessionPane && !!current?.selection && !sessionHasContent(current);
  }

  function renderLifecycleConfirmModal() {
    const dialog = $("#permission-confirm");
    if (!dialog) return;
    const modal = state?.lifecycleConfirmModal;
    const titleEl = $("#permission-confirm-title");
    const descEl = $("#permission-confirm-description");
    const confirmBtn = $("#permission-confirm [data-action=confirmPermission]");
    if (modal) {
      if (modal.kind === "archive-active") {
        titleEl.textContent = "Stop and archive this session?";
        descEl.textContent = (modal.title || modal.sessionId) + " is currently active. Stop running work and archive it?";
        confirmBtn.textContent = "Stop & archive";
        confirmBtn.classList.remove("is-destructive");
      } else {
        titleEl.textContent = "Delete session?";
        descEl.textContent = "Permanently delete \"" + (modal.title || modal.sessionId) + "\" (" + modal.sessionId + ")? This cannot be undone.";
        confirmBtn.textContent = "Delete permanently";
        confirmBtn.classList.add("is-destructive");
      }
      dialog.hidden = false;
      return;
    }
    if (!pendingPermission) {
      titleEl.textContent = "Change permissions";
      confirmBtn.textContent = "Continue";
      confirmBtn.classList.remove("is-destructive");
      dialog.hidden = true;
    }
  }

  function renderArchivedToast() {
    const toast = $("#session-archive-toast");
    if (!toast) return;
    toast.hidden = !state?.archivedToast;
  }

  function renderNewSessionModal() {
    const modalEl = $("#new-session-modal");
    const body = $("#new-session-body");
    if (!modalEl || !body) return;
    const modal = state?.newSessionModal;
    if (!modal || !modal.open) {
      modalEl.hidden = true;
      body.replaceChildren();
      mkdirNameInput = repoPathInput = baseBranchInput = branchNameInput = permissionPresetSelect = null;
      return;
    }
    body.replaceChildren();

    const hostLabel = el("label", "new-session-field");
    hostLabel.append(el("span", "", "Machine"));
    const hostSelect = el("select", "gb-select");
    hostSelect.dataset.action = "newSessionHost";
    for (const host of modal.hosts ?? []) {
      const opt = el("option", "", host.displayName + (host.isThisHost ? " (this machine)" : "") + (host.reachable === false ? " · offline" : ""));
      opt.value = host.hostId;
      opt.disabled = host.reachable === false;
      hostSelect.append(opt);
    }
    hostSelect.value = modal.selectedHostId || "";
    hostLabel.append(hostSelect);
    body.append(hostLabel);

    const agentLabel = el("label", "new-session-field");
    agentLabel.append(el("span", "", "Agent"));
    const agentSelect = el("select", "gb-select");
    agentSelect.dataset.action = "newSessionAgent";
    for (const agent of modal.agents ?? []) {
      const reason = !agent.installed ? " · not installed" : agent.loggedIn === false ? " · not signed in" : "";
      const opt = el("option", "", (agent.displayName || agent.provider) + reason);
      opt.value = agent.provider;
      opt.disabled = !agent.installed || agent.loggedIn === false;
      agentSelect.append(opt);
    }
    agentSelect.value = modal.selectedProvider || "";
    agentLabel.append(agentSelect);
    body.append(agentLabel);

    const targetToggle = el("div", "new-session-target-toggle");
    for (const [kind, label] of [["directory", "Directory"], ["worktree", "Git Worktree"]]) {
      const btn = el("button", "gb-button", label);
      btn.type = "button";
      btn.dataset.action = "setNewSessionTargetKind";
      btn.dataset.targetKind = kind;
      btn.setAttribute("aria-pressed", String((modal.targetKind || "directory") === kind));
      targetToggle.append(btn);
    }
    body.append(targetToggle);

    if ((modal.targetKind || "directory") === "directory") {
      body.append(el("div", "gb-muted gb-small new-session-path", modal.currentDir || "Choose directory"));
      const entriesList = el("div", "new-session-dir-list");
      for (const entry of modal.dirEntries ?? []) {
        const dirBtn = el("button", "gb-button new-session-dir-entry", entry.name + (entry.isGitRepo ? " (git)" : ""));
        dirBtn.type = "button";
        dirBtn.dataset.action = "browseNewSessionDir";
        dirBtn.dataset.path = entry.path;
        entriesList.append(dirBtn);
      }
      body.append(entriesList);
      const mkdirRow = el("div", "new-session-mkdir-row");
      mkdirNameInput = el("input", "gb-select");
      mkdirNameInput.type = "text";
      mkdirNameInput.placeholder = "New folder name";
      mkdirNameInput.setAttribute("aria-label", "New folder name");
      const mkdirBtn = el("button", "gb-button", "New Folder");
      mkdirBtn.type = "button";
      mkdirBtn.dataset.action = "mkdirNewSessionDir";
      mkdirRow.append(mkdirNameInput, mkdirBtn);
      body.append(mkdirRow);
    } else {
      const repoRow = el("div", "new-session-mkdir-row");
      repoPathInput = el("input", "gb-select");
      repoPathInput.type = "text";
      repoPathInput.placeholder = "Repository path";
      repoPathInput.value = modal.repoPath || modal.currentDir || "";
      const loadWtBtn = el("button", "gb-button", "Load worktrees");
      loadWtBtn.type = "button";
      loadWtBtn.dataset.action = "loadNewSessionWorktrees";
      repoRow.append(repoPathInput, loadWtBtn);
      body.append(repoRow);

      baseBranchInput = el("input", "gb-select");
      baseBranchInput.type = "text";
      baseBranchInput.placeholder = "Base branch (e.g. main)";
      baseBranchInput.value = modal.baseBranch || "";
      branchNameInput = el("input", "gb-select");
      branchNameInput.type = "text";
      branchNameInput.placeholder = "New worktree branch";
      branchNameInput.value = modal.branchName || "";
      body.append(baseBranchInput, branchNameInput);
    }

    const permLabel = el("label", "new-session-field");
    permLabel.append(el("span", "", "Permissions"));
    permissionPresetSelect = el("select", "gb-select");
    for (const [val, text] of [["safe", "Safe (ask before tools)"], ["yolo", "Autonomous (YOLO)"]]) {
      const opt = el("option", "", text);
      opt.value = val;
      permissionPresetSelect.append(opt);
    }
    permissionPresetSelect.value = modal.permissionPreset || "safe";
    permLabel.append(permissionPresetSelect);
    body.append(permLabel);

    if (modal.error) body.append(el("div", "gb-attachment-error", modal.error));

    const createBtn = $("#new-session-modal [data-action=createNewSession]");
    if (createBtn) createBtn.disabled = Boolean(modal.loading || !modal.selectedProvider);
    modalEl.hidden = false;
  }

  function renderNewChannelModal() {
    const modalEl = $("#new-channel-modal");
    const body = $("#new-channel-body");
    if (!modalEl || !body) return;
    const modal = state?.newChannelModal;
    if (!modal || !modal.open) {
      modalEl.hidden = true;
      detachChildren(body);
      body.replaceChildren();
      newChannelTitleInput = null;
      return;
    }
    detachChildren(body);
    body.replaceChildren();

    const selectedIds = Array.isArray(modal.selectedSessionIds) ? modal.selectedSessionIds : [];
    $('#new-channel-title').textContent = modal.kind === 'thread' ? 'New Thread' : 'New Channel';
    const titleField = el("label", "new-session-field");
    titleField.append(el("span", "", "Title"));
    newChannelTitleInput = el("input", "gb-select");
    newChannelTitleInput.type = "text";
    newChannelTitleInput.placeholder = modal.kind === 'thread' ? 'What is this Thread about?' : 'Channel name';
    newChannelTitleInput.value = modal.title || "";
    titleField.append(newChannelTitleInput);
    body.append(titleField);

    if (modal.kind === 'thread') {
      if (modal.error) body.append(el('div', 'gb-attachment-error', modal.error));
      const createBtn = $('#new-channel-modal [data-action=createNewChannel]');
      if (createBtn) createBtn.disabled = Boolean(modal.submitting);
      modalEl.hidden = false;
      return;
    }
    body.append(el("div", "new-session-field", "Sessions"));
    const list = el("div", "new-channel-participant-list");

    const humanRow = el("div", "gb-button new-channel-participant is-locked");
    humanRow.append(
      memberAvatar({ id: "human", name: "Human", identity: state.identity }, 20),
      el("span", "", "Human (You)"),
      el("span", "new-channel-participant-meta", "Default member")
    );
    list.append(humanRow);

    const sessions = modal.availableSessions ?? state.availableChannelSessions ?? [];
    for (const session of sessions) {
      const selected = selectedIds.includes(session.sessionId);
      const item = el("button", "gb-button new-channel-participant");
      item.type = "button";
      item.dataset.action = "toggleNewChannelSession";
      item.dataset.sessionId = session.sessionId;
      item.setAttribute("aria-pressed", String(selected));
      item.append(
        memberAvatar({ id: session.sessionId, name: session.title || session.sessionId, identity: session.identity ?? identity(session.sessionId) }, 20),
        el("span", "", session.title || session.sessionId),
        el("span", "new-channel-participant-meta", (session.agentType || "agent").toUpperCase() + " @" + (session.machineId || "local"))
      );
      list.append(item);
    }
    if (!sessions.length) {
      list.append(el("div", "gb-muted gb-small", "No Sessions available"));
    }
    body.append(list);

    if (modal.error) body.append(el("div", "gb-attachment-error", modal.error));
    const createBtn = $("#new-channel-modal [data-action=createNewChannel]");
    if (createBtn) createBtn.disabled = Boolean(modal.submitting);
    modalEl.hidden = false;
  }

  function update(next) {
    const previous = state;
    const changed = key => JSON.stringify(previous?.[key]) !== JSON.stringify(next[key]);
    const reset = changed("selection") || changed("tab");
    if (reset) {
      showAttachmentError("");
      if (previous) drafts.set(previous.tab + ":" + previous.selection, input.value);
      input.value = drafts.get(next.tab + ":" + next.selection) ?? "";
      isSteering = false;
      channelBindingDraft = { sessionId: "", nickname: "" };
      pendingPermission = null;
      $("#permission-confirm").hidden = true;
      closeEditor();
    }
    state = next;
    for (const [id, result] of Object.entries(state.submissionResults ?? {})) {
      const channelPending = pendingChannelIdempotency.get(id);
      if (channelPending && channelPending.key === result.requestID && result.accepted) {
        pendingChannelIdempotency.delete(id);
      }
      const pending = pendingSubmissions.get(id);
      if (!pending || pending.requestID !== result.requestID) continue;
      pendingSubmissions.delete(id);
      if (result.accepted) {
        if (pending.queueItemId) {
          const items = queuedFor(id);
          const index = items.findIndex(item => item.id === pending.queueItemId);
          if (index !== -1) items.splice(index, 1);
          if (Array.isArray(state.sessionQueue) && state.sessionQueue.some(item => (item.id || item.itemId) === pending.queueItemId)) {
            command("deleteSessionQueueItem", { id, itemId: pending.queueItemId });
          }
        }
        if (pending.files) {
          const current = attachmentDrafts.get(id) ?? [];
          attachmentDrafts.set(id, current.filter(file => !pending.files.includes(file)));
        }
        const key = (pending.tab ?? "sessions") + ":" + id;
        if ((draftRevisions.get(key) ?? 0) === pending.revision) {
          if (state.tab === (pending.tab ?? "sessions") && state.selection === id) {
            if (input.value === pending.text) input.value = "";
          } else if (drafts.get(key) === pending.text) {
            drafts.set(key, "");
          }
          if (pending.tab === 'channels') chatTargetDrafts.delete(id);
        }
      }
    }
    for (const [id, result] of Object.entries(state.superAgentSubmissionResults ?? {})) {
      const pending = pendingSuperAgentRequests.get(id);
      if (!pending || pending.key !== result.requestID) continue;
      if (result.accepted) {
        if (superAgentObjectiveFor(id).trim() === pending.objective && superAgentBudgetFor(id) === pending.limit) superAgentObjectives.delete(id);
        pendingSuperAgentRequests.delete(id);
      } else pendingSuperAgentRequests.set(id, { ...pending, inFlight: false });
    }
    renderAttachments();
    renderChatRecipients();
    renderChatControls();
    root.dataset.theme = state.theme;
    if (reset || changed("rows") || changed("theme") || changed("sessionArchiveFilter") || changed("collapsedChannels") || changed("capabilities")) renderSidebar();
    if (reset || changed("lifecycleConfirmModal")) renderLifecycleConfirmModal();
    if (reset || changed("archivedToast")) renderArchivedToast();
    if (reset || changed("newSessionModal")) renderNewSessionModal();
    if (reset || changed("newChannelModal") || changed("availableChannelSessions") || changed("identity")) renderNewChannelModal();
    if (reset || changed("sessionConfiguration") || changed("configurationInFlight")) renderSessionConfiguration();
    if (reset || changed("inventoryIssues")) {
      const issues = $("#session-inventory-issues");
      const visible = state.tab === "sessions" ? (state.inventoryIssues ?? []) : [];
      const labels = visible.map(issue => issue.agent + " sessions unavailable · " + issue.host);
      issues.replaceChildren(...labels.map(label => el("div", "", label)));
      issues.title = labels.join("\n");
      issues.setAttribute("aria-label", labels.join("; "));
      issues.hidden = !visible.length;
    }
    for (const name of $$(".gb-bot-name")) name.textContent = state.title;
    $(".gb-chat-pill").disabled = !state.selection;
    // The details panel belongs to a selection. Leaving it open with nothing
    // selected would report empty profile/member/configuration states that do
    // not exist (e.g. "No channel members" with no channel).
    if (!state.selection && !app.classList.contains("gb-no-details")) openDetails(false);
    $("#chat-stream").hidden = state.tab !== "channels" || !state.selection;
    $("#session-stream").hidden = state.tab !== "sessions";
    $("#project-stream").hidden = state.tab !== "machines" || !state.selection;
    $("#dsh-composer-dock").hidden = state.tab !== "sessions"
      || !(state.goal || state.todos?.length);
    $("#empty-stream").hidden = state.tab === "sessions" || ((state.tab === "channels" || state.tab === "machines") && !!state.selection);
    $("#empty-stream .gb-timestamp").textContent = state.tab === "machines" && state.detail
      ? state.detail.workspace : "Choose a conversation";
    input.disabled = !state.selection || state.tab === "machines" || state.canSend === false || (state.tab === "channels" && state.chatThread?.status === "archived");
    composer.querySelector("[data-action=composer-menu]").disabled = input.disabled;
    const sessionPane = state.tab === "sessions";
    const chat = $(".gb-chat");
    chat.classList.toggle("dsh-session-pane", sessionPane);
    chat.classList.toggle("is-dark", sessionPane && state.theme === "dark");
    const isHero = sessionIsHero(state, sessionPane);
    chat.classList.toggle("is-hero", isHero);
    const hero = $("#dsh-composer-hero");
    if (hero) hero.hidden = !isHero;
    const hint = $(".dsh-composer-hint");
    if (hint) hint.hidden = !sessionPane;
    const jump = $("#dsh-jump-latest");
    if (jump && !sessionPane) jump.hidden = true;
    if (!sessionPane) window.pharosAPI?.setQueue?.([]);
    if (input.disabled) {
      input.placeholder = state.tab === "channels" && state.chatThread?.status === "archived" ? "" : state.selection && state.tab !== "machines" ? "Loading conversation…" : "No conversation selected";
    } else if (isSteering) {
      input.placeholder = "Steer " + state.title + "…";
    } else if (sessionPane) {
      input.placeholder = state.tab === "sessions" ? "Describe what you want to build, / commands, @ files or sessions" : "Ask anything…";
    } else {
      input.placeholder = "Message " + state.title + "…";
    }
    resizeComposer();

    const error = $("#conversation-error");
    error.hidden = state.tab === "sessions" || !state.error;
    error.querySelector("span").textContent = state.error ?? "";
    if (reset || changed("serverQuestions") || changed("serverQuestionFailures")) window.pharosAPI?.setServerQuestions?.(state.serverQuestions ?? [], state.serverQuestionFailures ?? {});
    if (reset || changed("theme")) $("#server-question-slot")?.classList.toggle("theme-light", state.theme !== "dark");
    if (state.tab === "channels" && (reset || changed("messages") || changed("channelKanbanCards") || changed("theme"))) renderChannel(reset);
    if (state.tab === "machines" && (reset || changed("projectSessions") || changed("projectInventoryLoaded") || changed("machineUsage") || changed("machineUsageRefreshing") || changed("machineInventoryStale") || changed("machineStaleProviders") || changed("machineSessionFilter") || changed("machineResumeHint") || changed("selection"))) renderProject();
    if (state.tab === "sessions") {
      const renderer = window.pharosAPI;
      if (changed("theme")) renderer.setTheme(state.theme === "dark");
      if (reset || changed("turns")) renderer.setTurns(state.turns, reset);
      if (reset) renderer.setEmptyLabel(!!state.selection);
      if (reset || changed("streamingText")) renderer.setLiveText(state.streamingText);
      if (reset || changed("reasoningText")) renderer.setReasoning(state.reasoningText, reset);
      if (reset || changed("tools")) renderer.setTools(state.tools, reset);
      if (reset || changed("approval") || changed("answeredApprovals") || changed("question") || changed("answeredQuestions") || changed("hitlCapabilities") || changed("detail")) {
        const agent = state.detail?.agent;
        const capabilities = (state.hitlCapabilities ?? []).find(item => item && (item.provider === agent || item.provider === state.detail?.agentType));
        renderer.setApproval(state.approval, state.answeredApprovals ?? [], capabilities ?? null, state.question ?? null, state.answeredQuestions ?? []);
      }
      if (reset || changed("goal") || changed("todos")) renderer.setProgress(state.goal, state.todos ?? [], reset);
      if (reset || changed("activity")) renderer.setRunning(state.activity === "working");
      if (reset || changed("commandResult")) renderer.setCommandResult(state.commandResult);
      if (reset || changed("error")) renderer.setError(state.error);
      if (reset && changed("selection")) gitCommitMessage = "";
      if (Array.isArray(state.sessionQueue) && state.selection) {
        const existing = sessionQueues.get(state.selection) ?? [];
        sessionQueues.set(state.selection, state.sessionQueue.map(item => {
          const id = item.id || item.itemId;
          const match = existing.find(entry => entry.id === id);
          return { id, text: item.text, state: item.state || "pending", files: match?.files ?? [] };
        }));
      }
      if (reset || changed("activity") || changed("approval") || changed("sessionQueue")) renderSessionQueue();
      const becameIdle = previous?.activity === "working" && state.activity !== "working";
      const approvalCleared = previous?.approval && !state.approval && state.activity !== "working";
      if (becameIdle || approvalCleared) queueMicrotask(() => flushQueue(state.selection));
    }
    applyIdentity();
    if (!app.classList.contains("gb-no-details") && (reset || changed("detail") || changed("turns") || changed("tools") || changed("messages") || changed("members") || changed("attachments") || changed("capabilities") || changed("sessionGitStatus") || changed("sessionGitResult") || changed("canBindChannelSession") || changed("channelBindingInFlight") || changed("channelBindingCandidates") || changed("channelKanbanCards") || changed("chatSuperAgent") || changed("channelSuperAgentInFlight") || changed("channelJoinPrompt"))) renderDetails();
    if (!$(".gb-avatar-editor").hidden && (changed("identity") || changed("theme"))) {
      renderEditor();
      if (changed("identity")) avatarMounts.get($(".gb-profile .gb-avatar"))?.mount.spin();
    }
  }

  root.addEventListener("click", event => {
    if (!state) return;
    const button = event.target.closest("button");
    const rail = $("[data-action=rail-nav]");
    if (button !== rail) rail.setAttribute("aria-expanded", "false");
    if (!button) {
      if (!menu.contains(event.target)) setMenu(false);
      if (!$("#session-row-menu")?.contains(event.target)) hideSessionRowMenu();
      return;
    }
    const { action, tab, select, detail, mention, shape, color } = button.dataset;
    if (tab) command("selectTab", { tab });
    if (select) command("selectRow", { id: select, tab: state.tab, ...(button.dataset.conversation ? { conversation: JSON.parse(button.dataset.conversation) } : {}) });
    if (detail) {
      detailTab = detail;
      closeEditor();
      renderDetails();
    }
    if (mention) {
      if (state.tab !== 'channels' || !state.conversation) return;
      const known = (state.chatRecipients ?? state.members ?? []).find(member => member.id === mention && member.id !== 'human');
      if (!known) return;
      const targets = chatTargetDrafts.get(state.selection) ?? [];
      chatTargetDrafts.set(state.selection, [...new Set([...targets, known.id])]);
      const draftKey = state.tab + ':' + state.selection;
      draftRevisions.set(draftKey, (draftRevisions.get(draftKey) ?? 0) + 1);
      renderChatRecipients();
      input.focus();
      resizeComposer();
      setMenu(false);
    }
    if (shape || color) command("avatar", { id: state.selection, tab: state.tab, shape: shape ?? state.identity.shape, color: color ?? state.identity.color });
    switch (action) {
      case "cancelPermission":
        if (state.lifecycleConfirmModal) command("dismissLifecycleModal");
        else { pendingPermission = null; $("#permission-confirm").hidden = true; input.focus(); }
        break;
      case "confirmPermission": {
        if (state.lifecycleConfirmModal) {
          command("confirmLifecycleModal");
          break;
        }
        const pending = pendingPermission;
        pendingPermission = null; $("#permission-confirm").hidden = true;
        if (pending && state.tab === "sessions" && state.selection === pending.id) command("sessionConfig", { tab: "sessions", ...pending });
        break;
      }
      case "setSessionArchiveFilter":
        command("setSessionArchiveFilter", { filter: button.dataset.filter });
        break;
      case 'toggleChannel':
        command('toggleChannel', { conversation: { kind: 'channel', channelId: button.dataset.channelId } });
        break;
      case 'openNewThreadModal':
        command('openNewThreadModal', { id: state.selection });
        break;
      case 'archiveThread':
      case 'reopenThread':
        command(action, { id: state.selection });
        break;
      case 'removeChatRecipient': {
        const targets = chatTargetDrafts.get(state.selection) ?? [];
        chatTargetDrafts.set(state.selection, targets.filter(id => id !== button.dataset.memberId));
        const key = state.tab + ':' + state.selection;
        draftRevisions.set(key, (draftRevisions.get(key) ?? 0) + 1);
        renderChatRecipients(); break;
      }
      case "openNewChannelModal":
        command("openNewChannelModal");
        break;
      case "closeNewChannelModal":
        command("closeNewChannelModal");
        break;
      case "toggleNewChannelSession":
        command("toggleNewChannelSession", {
          sessionId: button.dataset.sessionId,
          title: newChannelTitleInput?.value ?? ""
        });
        break;
      case "createNewChannel":
        command("createNewChannel", {
          title: newChannelTitleInput?.value?.trim() || state.newChannelModal?.title || "",
          sessionIds: state.newChannelModal?.selectedSessionIds ?? []
        });
        break;
      case "sessionRowMenu": {
        const targetRow = (state.rows ?? []).find(r => r.id === button.dataset.sessionId);
        if (targetRow) openSessionRowMenu(button, targetRow);
        break;
      }
      case "archiveSession":
        hideSessionRowMenu();
        command("archiveSession", { id: button.dataset.sessionId || state.selection, title: button.dataset.sessionTitle });
        break;
      case "restoreSession":
        hideSessionRowMenu();
        command("restoreSession", { id: button.dataset.sessionId || state.selection });
        break;
      case "undoArchiveSession":
        command("undoArchiveSession");
        break;
      case "dismissArchivedToast":
        command("dismissArchivedToast");
        break;
      case "promptDeleteSession":
        hideSessionRowMenu();
        command("promptDeleteSession", { id: button.dataset.sessionId || state.selection, title: button.dataset.sessionTitle });
        break;
      case "openNewSessionModal":
        command("openNewSessionModal");
        break;
      case "closeNewSessionModal":
        command("closeNewSessionModal");
        break;
      case "setNewSessionTargetKind":
        command("setNewSessionTargetKind", { targetKind: button.dataset.targetKind });
        break;
      case "browseNewSessionDir":
        command("browseNewSessionDir", { path: button.dataset.path });
        break;
      case "mkdirNewSessionDir":
        if (mkdirNameInput?.value.trim()) command("mkdirNewSessionDir", { name: mkdirNameInput.value.trim() });
        break;
      case "loadNewSessionWorktrees":
        command("loadNewSessionWorktrees", { repoPath: repoPathInput?.value.trim() || state.newSessionModal?.currentDir });
        break;
      case "createNewSession":
        command("createNewSession", {
          repoPath: repoPathInput?.value.trim() || state.newSessionModal?.repoPath || state.newSessionModal?.currentDir,
          baseBranch: baseBranchInput?.value.trim() || "",
          branchName: branchNameInput?.value.trim() || "",
          permissionPreset: permissionPresetSelect?.value || "safe"
        });
        break;
      case "setMachineSessionFilter":
        command("setMachineSessionFilter", { filter: button.dataset.filter });
        break;
      case "open-project-session":
        command("openProjectSession", {
          sessionId: button.dataset.sessionId,
          provenance: button.dataset.provenance || "",
          resumeCommand: button.dataset.resumeCommand || ""
        });
        break;
      case "compact":
        app.classList.toggle("gb-compact");
        break;
      case "rail-nav":
        rail.setAttribute("aria-expanded", String(rail.getAttribute("aria-expanded") === "false"));
        if (rail.getAttribute("aria-expanded") === "true") $("[data-tab][aria-selected=true]").focus();
        break;
      case "main-bot":
        command("selectTab", { tab: "sessions" });
        break;
      case "search":
        search.hidden = !search.hidden;
        if (!search.hidden) search.focus();
        else { search.value = ""; renderSidebar(); }
        break;
      case "details": openDetails(app.classList.contains("gb-no-details")); break;
      case "close-details": openDetails(false); break;
      case "avatar-editor":
        if ($(".gb-avatar-editor").hidden) {
          $(".gb-avatar-editor").hidden = false;
          renderEditor();
        } else closeEditor();
        break;
      case "composer-menu": setMenu(menu.hidden); break;
      case "attach-files": fileSelectionSession = state.selection; fileInput.click(); setMenu(false); break;
      case "remove-attachment": {
        const files = attachmentDrafts.get(state.selection) ?? [];
        files.splice(Number(button.dataset.index), 1); renderAttachments(); resizeComposer(); break;
      }
      case "bindChannelSession":
        command("bindChannelSession", { id: state.selection, tab: state.tab, sessionId: channelBindingDraft.sessionId, nickname: channelBindingDraft.nickname });
        break;
      case "steering":
        isSteering = !isSteering;
        input.placeholder = isSteering ? "Steer " + state.title + "…" : (state.tab === "sessions" ? "Describe what you want to build, / commands, @ files or sessions" : "Message " + state.title + "…");
        input.focus();
        setMenu(false);
        break;
      case "reset-avatar": command("resetAvatar", { id: state.selection, tab: state.tab }); break;
      case "stop":
      case "revive":
      case "dismissError": command(action, { id: state.selection, tab: state.tab }); break;
      case "commitSessionGit":
        if (gitCommitMessage.trim()) command("commitSessionGit", { id: state.selection, message: gitCommitMessage.trim(), stageAll: true });
        break;
      case "pushSessionGit":
      case "createSessionPr":
      case "deleteSessionWorktree": command(action, { id: state.selection }); break;
      case "refreshMachineUsage": command("refreshMachineUsage", { id: state.selection }); break;
      case 'dispatchSuperAgent': {
        const objective = superAgentObjectiveFor().trim();
        if (!objective || !state.chatSuperAgent?.memberId || state.channelSuperAgentInFlight) break;
        const limit = superAgentBudgetFor();
        const previous = pendingSuperAgentRequests.get(state.selection);
        if (previous?.inFlight) break;
        const idempotencyKey = previous?.objective === objective && previous.limit === limit ? previous.key : crypto.randomUUID();
        pendingSuperAgentRequests.set(state.selection, { key: idempotencyKey, objective, limit, inFlight: true });
        command('dispatchSuperAgent', { id: state.selection, objective, maxAutomaticDeliveries: limit, idempotencyKey });
        break;
      }
      case "createKanbanCard":
        if (kanbanCardTitle.trim()) {
          command("createKanbanCard", { id: state.selection, title: kanbanCardTitle.trim() });
          kanbanCardTitle = "";
        }
        break;
      case "deleteKanbanCard":
        command("deleteKanbanCard", { id: state.selection, cardId: button.dataset.cardId });
        break;
      case "copyChannelJoinPrompt":
        command("copyChannelJoinPrompt", { id: state.selection });
        break;
      case "settings": command(action); break;
    }
  });

  root.addEventListener("change", event => {
    if (event.target.dataset.action === "newSessionHost") { command("selectNewSessionHost", { hostId: event.target.value }); return; }
    if (event.target.dataset.action === "newSessionAgent") { command("selectNewSessionAgent", { provider: event.target.value }); return; }
    if (event.target.dataset.action === "channelBindingSession") { channelBindingDraft.sessionId = event.target.value; refreshChannelBindingButton(); return; }
    if (event.target.dataset.action === "sessionConfig") {
      const control = event.target;
      const pending = { id: state.selection, configId: control.dataset.configId, value: control.value };
      if (pending.configId === "dsh-permission" && ["danger-full-access", "auto"].includes(pending.value)) {
        pendingPermission = pending;
        $("#permission-confirm-description").textContent = pending.value === "auto"
          ? "Auto review is experimental and uses an automated reviewer for eligible actions."
          : "Full access allows the agent to operate outside the normal sandbox. Review the Session's approval policy before continuing.";
        $("#permission-confirm").hidden = false;
        $("#permission-confirm [data-action=cancelPermission]").focus();
      } else command("sessionConfig", { tab: state.tab, ...pending });
      renderSessionConfiguration();
      return;
    }
    const control = event.target;
    const action = control.dataset.action;
    if (action === 'assignThread') { command('assignThread', { id: state.selection, memberId: control.value || null }); return; }
    if (action === 'channelBindingNickname') { channelBindingDraft.nickname = control.value; refreshChannelBindingButton(); return; }
    if (action === 'superAgentLimit') { superAgentBudgets.set(state.selection, Number(control.value) || 6); return; }
    if (action === 'setChatCoordinator') { command('setChannelSuperAgent', { id: state.selection, mode: control.value ? 'builtin' : 'none', ...(control.value ? { memberId: control.value } : {}) }); return; }
    if (action === "kanbanCardStatus") {
      command("updateKanbanCard", { id: state.selection, cardId: control.dataset.cardId, status: control.value });
      return;
    }
    if (action === "model" || action === "mode") command(action, {
      id: state.selection, tab: state.tab, value: action === "model" ? control.value : (control.checked ? "yolo" : "safe")
    });
  });
  root.addEventListener("input", event => {
    if (event.target.dataset.action === "channelBindingNickname") { channelBindingDraft.nickname = event.target.value; refreshChannelBindingButton(); }
    if (event.target.dataset.action === "gitCommitMessage") {
      gitCommitMessage = event.target.value;
      const commitBtn = $("[data-action=commitSessionGit]");
      if (commitBtn) commitBtn.disabled = !state?.sessionGitStatus?.dirty || !gitCommitMessage.trim();
    }
    if (event.target.dataset.action === "superAgentObjective") {
      superAgentObjectives.set(state.selection, event.target.value);
      const dispatchBtn = $("[data-action=dispatchSuperAgent]");
      if (dispatchBtn) dispatchBtn.disabled = !!state?.channelSuperAgentInFlight || !superAgentObjectiveFor().trim() || !state.chatSuperAgent?.memberId;
    }
    if (event.target.dataset.action === "kanbanCardTitle") {
      kanbanCardTitle = event.target.value;
      const addCardBtn = $("[data-action=createKanbanCard]");
      if (addCardBtn) addCardBtn.disabled = !kanbanCardTitle.trim();
    }
  });
  search.addEventListener("input", renderSidebar);
  overflow.addEventListener("pointerenter", () => clearTimeout(overflowTimer));
  overflow.addEventListener("pointerleave", scheduleOverflowClose);
  $(".gb-bot-list").addEventListener("scroll", hideOverflow);
  window.addEventListener("resize", hideOverflow);
  input.addEventListener("input", () => {
    if (state) {
      const key = state.tab + ":" + state.selection;
      draftRevisions.set(key, (draftRevisions.get(key) ?? 0) + 1);
    }
    resizeComposer();
  });
  fileInput.addEventListener("change", () => {
    if (state.tab !== "sessions" || !attachmentsAllowed() || state.selection !== fileSelectionSession) { fileInput.value = ""; return; }
    fileSelectionSession = null;
    const files = [...(attachmentDrafts.get(state.selection) ?? []), ...fileInput.files];
    fileInput.value = "";
    if (files.length > 5 || files.reduce((sum, file) => sum + file.size, 0) > 10000000) {
      showAttachmentError("Choose up to five files, 10 MB total."); return;
    }
    showAttachmentError("");
    attachmentDrafts.set(state.selection, files); renderAttachments(); resizeComposer();
  });
  input.addEventListener("keydown", event => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      composer.requestSubmit();
    }
  });
  const pendingChannelIdempotency = new Map();
  function channelIdempotencyKeyFor(channelId, text, targetMemberIds) {
    const existing = pendingChannelIdempotency.get(channelId);
    if (existing && existing.text === text && JSON.stringify(existing.targetMemberIds) === JSON.stringify(targetMemberIds)) return existing.key;
    const key = crypto.randomUUID();
    pendingChannelIdempotency.set(channelId, { text, key, targetMemberIds: [...targetMemberIds] });
    return key;
  }
  composer.addEventListener("submit", async event => {
    event.preventDefault();
    if (document.activeElement && document.activeElement.closest("#session-config-controls")) return;
    const text = input.value.trim();
    const id = state.selection, tab = state.tab, steering = isSteering;
    const files = tab === "sessions" ? [...(attachmentDrafts.get(id) ?? [])] : [];
    if ((!text && !files.length) || input.disabled || !id) return;
    if (files.length && (steering || text.startsWith("/"))) { showAttachmentError("Attachments cannot be used with commands or steering."); return; }
    const conversation = tab === 'channels' && state.conversation ? JSON.parse(JSON.stringify(state.conversation)) : null;
    if (tab === 'channels' && !conversation) return;
    const targetMemberIds = tab === 'channels' ? [...(chatTargetDrafts.get(id) ?? [])] : [];
    const preserve = tab === 'sessions' || tab === 'channels';
    const queueInstead = tab === "sessions" && state.activity === "working" && !steering;
    if (queueInstead && files.length) { showAttachmentError("Queued messages with attachments are not supported yet."); return; }
    if (queueInstead && !Array.isArray(state.sessionQueue)) { showAttachmentError("The session queue is unavailable."); return; }
    if (queueInstead && pendingSubmissions.has(id)) return;
    if (queueInstead && text.startsWith("/")) { showAttachmentError("Commands cannot be queued."); return; }
    if (!queueInstead && pendingSubmissions.has(id)) return;
    const requestID = tab === 'channels' ? channelIdempotencyKeyFor(id, text, targetMemberIds)
      : preserve && !queueInstead ? crypto.randomUUID() : undefined;
    if (preserve && !queueInstead) pendingSubmissions.set(id, { requestID, tab, conversation, text: input.value, files, revision: draftRevisions.get(tab + ":" + id) ?? 0 });
    let encodedFiles = [];
    try {
      if (files.length) encodedFiles = await Promise.all(files.map(file => new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => {
          const result = String(reader.result ?? "");
          const separator = result.indexOf(",");
          const header = separator === -1 ? "" : result.slice(0, separator);
          const declared = /^data:([^;,]+)/.exec(header)?.[1];
          resolve({
            name: file.name,
            contentType: declared || file.type || "",
            data: separator === -1 ? result : result.slice(separator + 1)
          });
        };
        reader.onerror = () => reject(reader.error); reader.readAsDataURL(file);
      })));
    } catch (_) { pendingSubmissions.delete(id); if (state.selection === id && state.tab === tab) showAttachmentError("Unable to read attachment."); return; }
    if (state.selection !== id || state.tab !== tab) { pendingSubmissions.delete(id); return; }
    if (queueInstead) {
      const queueRequestID = crypto.randomUUID();
      pendingSubmissions.set(id, { requestID: queueRequestID, text: input.value, files: [], revision: draftRevisions.get("sessions:" + id) ?? 0 });
      command("enqueueSessionPrompt", { id, text, requestID: queueRequestID });
      return;
    }
    command("send", { id, tab, text, steer: steering, requestID, files: encodedFiles, ...(conversation ? { conversation, targetMemberIds } : {}) });
    if (!preserve) input.value = "";
    resizeComposer();
  });
  root.addEventListener("keydown", event => {
    if (pendingPermission && event.key === "Tab") {
      const cancel = $("#permission-confirm [data-action=cancelPermission]");
      const confirm = $("#permission-confirm [data-action=confirmPermission]");
      if (event.shiftKey && document.activeElement === cancel) { confirm.focus(); event.preventDefault(); }
      else if (!event.shiftKey && document.activeElement === confirm) { cancel.focus(); event.preventDefault(); }
      return;
    }
    if (event.key !== "Escape") return;
    if (state?.lifecycleConfirmModal) { command("dismissLifecycleModal"); event.preventDefault(); return; }
    if (state?.newSessionModal?.open) { command("closeNewSessionModal"); event.preventDefault(); return; }
    if (state?.newChannelModal?.open) { command("closeNewChannelModal"); event.preventDefault(); return; }
    if (openSessionMenuId) { hideSessionRowMenu(); event.preventDefault(); return; }
    if (pendingPermission) { pendingPermission = null; $("#permission-confirm").hidden = true; input.focus(); event.preventDefault(); return; }
    if (overflowAnchor) {
      hideOverflow();
      event.preventDefault();
      return;
    }
    const rail = $("[data-action=rail-nav]");
    if (rail.getAttribute("aria-expanded") === "true") {
      rail.setAttribute("aria-expanded", "false");
      rail.focus();
      return;
    }
    if (!menu.hidden) { setMenu(false); lastStopEscape = 0; }
    else if (!$(".gb-avatar-editor").hidden) { closeEditor(); lastStopEscape = 0; }
    else if (!app.classList.contains("gb-no-details")) { openDetails(false); lastStopEscape = 0; }
    else {
      const canStop = state?.tab === "sessions" && state.activity === "working" && state.capabilities?.stop === true;
      const now = Date.now();
      if (canStop && now - lastStopEscape < 500) {
        lastStopEscape = 0;
        command("stop");
        event.preventDefault();
        return;
      }
      lastStopEscape = canStop ? now : 0;
    }
  });

  window.addEventListener("pharos-queue", event => onQueueAction(event.detail));

  window.pharosWorkspace = Object.freeze({ update, sessionHasContent, sessionIsHero });
  window.pharosTransport.start();
})();
