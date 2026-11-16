// One boundary for native WebKit and the Rust HTTP/WS API.
(() => {
  const bridge = window.webkit?.messageHandlers?.pharosBridge;
  let state;
  let collections = { sessions: [], threads: [], machines: [] };
  let generation = 0;
  let socketGeneration = 0;
  let reconnectTimer = null;
  let reconnectDelay = 200;
  let archivedToastTimer = null;
  let lifecycleOpSeq = 0;
  const disconnected = 'Live updates disconnected; reconnecting…';
  const defaultIdentity = { shape: 'sphere', color: 'black' };
  // The human's avatar identity is persisted by the Rust member API
  // (`GET/PATCH /api/v1/members/human`); the workspace renders it everywhere.
  let identity = { ...defaultIdentity };
  const enc = encodeURIComponent;
  const unavailable = action => { throw new Error(`${action} is unavailable: the Rust API does not expose this operation`); };
  const attachmentTypes = {
    txt: 'text/plain', md: 'text/markdown', markdown: 'text/markdown', csv: 'text/csv',
    json: 'application/json', png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', pdf: 'application/pdf'
  };
  const allowedAttachmentTypes = Object.values(attachmentTypes);
  function attachmentContentType(file) {
    const declared = String(file?.contentType ?? file?.type ?? '').split(';', 1)[0].trim().toLowerCase();
    if (allowedAttachmentTypes.includes(declared)) return declared;
    const name = String(file?.name ?? '');
    const extension = name.includes('.') ? name.split('.').pop().toLowerCase() : '';
    return attachmentTypes[extension] ?? (declared || 'application/octet-stream');
  }
  async function requestError(path, response) {
    let detail = null;
    try { detail = await response.json(); } catch { /* non-JSON error body */ }
    const server = detail?.error;
    const message = server?.message || server?.code || response.statusText || 'Request failed';
    const error = new Error(`${path}: ${response.status} ${message}`);
    error.status = response.status;
    error.code = server?.code ?? null;
    error.details = server?.details ?? null;
    return error;
  }
  async function request(path, body, method) {
    const options = { method: method || (body === undefined ? 'GET' : 'POST') };
    if (body !== undefined) {
      options.headers = { 'Content-Type': 'application/json' };
      options.body = JSON.stringify(body);
    }
    const response = await fetch(path, options);
    if (!response.ok) throw await requestError(path, response);
    return response.json();
  }
  function publish() { if (state && window.pharosWorkspace) window.pharosWorkspace.update({ ...state }); }
  function stableHash(text) {
    let hash = 2166136261;
    for (const char of text) hash = Math.imul(hash ^ char.codePointAt(0), 16777619);
    return hash >>> 0;
  }
  function seededIdentity(seed) {
    const avatars = window.pharosAvatars;
    const colors = Array.isArray(avatars?.seedColors) && avatars.seedColors.length
      ? avatars.seedColors
      : (avatars?.colors && typeof avatars.colors === 'object' ? Object.keys(avatars.colors) : []);
    if (!avatars?.shapes?.length || !colors.length) return { ...identity };
    const hash = stableHash(String(seed ?? ''));
    return { shape: avatars.shapes[hash % avatars.shapes.length], color: colors[(hash >>> 8) % colors.length] };
  }
  function normalizeThreadMemberIds(raw) {
    const out = ['human'];
    for (const entry of Array.isArray(raw) ? raw : []) {
      const trimmed = String(entry ?? '').trim();
      if (trimmed && !out.includes(trimmed)) out.push(trimmed);
    }
    return out;
  }
  function normalizeThreadMembersList(rawMembers) {
    const out = [];
    const seen = new Set();
    let human = null;
    for (const member of Array.isArray(rawMembers) ? rawMembers : []) {
      if (!member?.id) continue;
      if (member.id === 'human') {
        human = { ...member, agent: member.agent || 'human', machine: member.machine || 'local', status: member.status || 'online', identity: { ...identity, ...(member.identity || {}) } };
      } else if (!seen.has(member.id)) {
        seen.add(member.id);
        out.push(member);
      }
    }
    return [
      human ?? { id: 'human', name: 'Human', agent: 'human', machine: 'local', status: 'online', sessionId: null, avatarSeed: 'human', identity: { ...identity }, settings: null },
      ...out
    ];
  }
  function threadKindForIds(memberIds) {
    const agentCount = normalizeThreadMemberIds(memberIds).filter(id => id !== 'human').length;
    return agentCount <= 1 ? 'direct' : 'group';
  }
  function visibleThreads(threads, filter) {
    const mode = ['all', 'direct', 'group'].includes(filter) ? filter : 'all';
    if (mode === 'all') return threads;
    return threads.filter(item => threadKindForIds(item?.memberIds) === mode);
  }
  function threadRowMembers(item, activeMembers) {
    const ids = normalizeThreadMemberIds(item?.memberIds);
    const activeById = new Map((Array.isArray(activeMembers) ? activeMembers : []).map(m => [m.id, m]));
    return ids.map(memberId => {
      if (memberId === 'human') {
        const existing = activeById.get('human');
        return {
          id: 'human',
          name: existing?.name || 'Human',
          agent: 'human',
          machine: 'local',
          identity: existing?.identity ?? { ...identity }
        };
      }
      const existing = activeById.get(memberId);
      if (existing) return existing;
      return { id: memberId, name: memberId, identity: seededIdentity(memberId) };
    });
  }
  function row(item, tab, activeMembers = null) {
    const id = tab === 'sessions' ? item.sessionId : tab === 'threads' ? item.threadId : item.machineId;
    if (tab === 'threads') {
      const members = threadRowMembers(item, state?.selection === id ? activeMembers : null);
      const threadKind = threadKindForIds(members.map(member => member.id));
      const count = members.length;
      const subtitle = `${threadKind === 'direct' ? '1-on-1' : 'Group'} · ${count} ${count === 1 ? 'member' : 'members'}`;
      return { id, title: item.title || item.name || id, subtitle, identity: { ...identity }, members, threadKind };
    }
    const subtitle = tab === 'sessions'
      ? item.agentType
      : tab === 'machines'
        ? `${item.sessionCount} ${item.sessionCount === 1 ? 'session' : 'sessions'}${item.reachable === false ? ' · offline' : ''}`
        : '';
    const extra = tab === 'sessions'
      ? { archived: Boolean(item.archived), archivedAt: item.archivedAt ?? null, status: item.status ?? null, machineId: item.machineId ?? null }
      : {};
    return { id, title: item.title || item.name || id, subtitle, identity: { ...identity }, members: [], ...extra };
  }
  function turn(t) {
    return { ...t, steps: (t.assistantText || []).length ? [{ stepId: `${t.turnId}-step1`, stepNumber: 1, status: 'completed', blocks: t.assistantText.map((text, i) => ({ blockId: `${t.turnId}-${i}`, kind: { type: 'assistantText', text } })) }] : [] };
  }
  function normalizeApproval(approval) {
    const choices = { allowedOnce: 'allowed_once', allowedAlways: 'allowed_always' };
    return { ...approval, availableChoices: approval.availableChoices?.map(choice => choices[choice] || choice) };
  }
  function upsertApproval(approval) {
    const normalized = normalizeApproval(approval);
    const index = state.pendingApprovals.findIndex(item => item.approvalId === normalized.approvalId);
    if (index === -1) state.pendingApprovals.push(normalized);
    else state.pendingApprovals[index] = normalized;
  }
  function removeApproval(approvalId) {
    state.pendingApprovals = state.pendingApprovals.filter(item => item.approvalId !== approvalId);
  }
  function pickApproval() {
    if (!state.selection) return null;
    const pending = state.pendingApprovals.filter(item => item.sessionId === state.selection);
    pending.sort((a, b) => String(a.createdAt || '').localeCompare(String(b.createdAt || '')));
    return pending[0] ?? null;
  }
  function syncApproval() { state.approval = pickApproval(); }
  async function loadApprovals() {
    const snapshot = await request('/api/v1/approvals?state=pending');
    state.pendingApprovals = (Array.isArray(snapshot?.approvals) ? snapshot.approvals : []).map(normalizeApproval);
    if (Array.isArray(snapshot?.capabilities)) state.hitlCapabilities = snapshot.capabilities;
    syncApproval();
    publish();
  }
  // Questions are a separate family from approvals (separate endpoint, outcome
  // vocabulary and durable store). They never go through ApprovalDecision.
  function normalizeQuestion(question) {
    return { ...question, questions: Array.isArray(question.questions) ? question.questions : [] };
  }
  function upsertQuestion(question) {
    const normalized = normalizeQuestion(question);
    const index = state.pendingQuestions.findIndex(item => item.requestId === normalized.requestId);
    if (index === -1) state.pendingQuestions.push(normalized);
    else state.pendingQuestions[index] = normalized;
  }
  function removeQuestion(requestId) {
    state.pendingQuestions = state.pendingQuestions.filter(item => item.requestId !== requestId);
  }
  function pickQuestion() {
    if (!state.selection) return null;
    const pending = state.pendingQuestions.filter(item => item.sessionId === state.selection);
    pending.sort((a, b) => String(a.createdAt || '').localeCompare(String(b.createdAt || '')));
    return pending[0] ?? null;
  }
  function syncQuestion() { state.question = pickQuestion(); }
  async function loadQuestions() {
    const snapshot = await request('/api/v1/questions?state=pending');
    state.pendingQuestions = (Array.isArray(snapshot?.questions) ? snapshot.questions : []).map(normalizeQuestion);
    if (Array.isArray(snapshot?.capabilities)) state.hitlCapabilities = snapshot.capabilities;
    syncQuestion();
    publish();
  }
  // Hydration for reload/reconnect: both queues in one call, each card anchored
  // independently (an approval and a question may be pending at once).
  async function loadInteractions() {
    if (!state?.selection) {
      state.pendingApprovals = [];
      state.pendingQuestions = [];
      syncApproval();
      syncQuestion();
      return;
    }
    try {
      const snapshot = await request(`/api/v1/sessions/${enc(state.selection)}/interactions`);
      state.pendingApprovals = (Array.isArray(snapshot?.approvals) ? snapshot.approvals : []).map(normalizeApproval);
      state.pendingQuestions = (Array.isArray(snapshot?.questions) ? snapshot.questions : []).map(normalizeQuestion);
      if (Array.isArray(snapshot?.capabilities)) state.hitlCapabilities = snapshot.capabilities;
      syncApproval();
      syncQuestion();
    } catch {
      // Older servers may not expose the combined hydration route: fall back to
      // the two additive snapshots rather than hiding a pending interaction.
      await loadApprovals().catch(() => {});
      await loadQuestions().catch(() => {});
    }
    publish();
  }
  // Answered history is additive: the server snapshot is authoritative on
  // reload, and a local redacted summary gives instant feedback on submit.
  // Secret values are never copied into this structure.
  function answeredSummary(approval, payload) {
    const questions = Array.isArray(approval?.kind?.questions) ? approval.kind.questions : [];
    const answers = [];
    for (const question of questions) {
      const values = payload?.answers?.[question.id];
      if (!Array.isArray(values) || !values.length) continue;
      if (question.isSecret) {
        answers.push({ questionId: question.id, question: question.question, selected: [], secretProvided: true });
        continue;
      }
      const options = Array.isArray(question.options) ? question.options : [];
      const selected = values.filter(value => typeof value === 'string' && value && options.includes(value));
      const text = values.find(value => typeof value === 'string' && value && !options.includes(value));
      const entry = { questionId: question.id, question: question.question, selected };
      if (text) entry.text = text;
      answers.push(entry);
    }
    const decision = ['rejected', 'cancelled', 'skipped'].includes(payload?.choice) ? payload.choice : payload?.choice === 'allowed_session' ? 'allowedSession' : 'allowedOnce';
    return { approvalId: approval.approvalId, sessionId: approval.sessionId, kind: approval.kind, decision, answers, state: 'resolved' };
  }
  function noteAnswered(approval, payload) {
    if (!approval?.approvalId) return;
    const summary = answeredSummary(approval, payload);
    state.answeredApprovals = [...(state.answeredApprovals ?? []).filter(item => item.approvalId !== summary.approvalId), summary];
  }
  function dropAnswered(approvalId) {
    state.answeredApprovals = (state.answeredApprovals ?? []).filter(item => item.approvalId !== approvalId);
  }
  function syncAnswered() {
    // Keep only the selected session's recently answered interactions.
    state.answeredApprovals = (state.answeredApprovals ?? []).filter(item => item.sessionId === state.selection);
  }
  async function loadAnswered() {
    if (!state?.selection) { state.answeredApprovals = []; return; }
    try {
      const snapshot = await request(`/api/v1/approvals?state=resolved&sessionId=${enc(state.selection)}`);
      state.answeredApprovals = (Array.isArray(snapshot?.approvals) ? snapshot.approvals : []).map(item => ({ ...item }));
    } catch {
      // Answered history is additive. A failed fetch must not hide the pending
      // approval, so keep whatever redacted summaries we already showed.
    }
  }
  async function loadAnsweredQuestions() {
    if (!state?.selection) { state.answeredQuestions = []; return; }
    try {
      const snapshot = await request(`/api/v1/questions?state=resolved&sessionId=${enc(state.selection)}`);
      state.answeredQuestions = (Array.isArray(snapshot?.questions) ? snapshot.questions : []).map(item => ({ ...item }));
    } catch {
      // Answered history is additive: a failed fetch must not hide the pending
      // question, so keep whatever read-only summaries we already showed.
    }
  }
  // Member settings view -> the roster shape the workspace renders.
  function memberView(member) {
    const name = member?.nick || member?.memberId || '';
    const settings = member?.settings && typeof member.settings === 'object' ? member.settings : null;
    const avatarSeed = member?.sessionId || member?.memberId || name;
    const view = {
      id: member?.memberId ?? name,
      name,
      agent: member?.agentType ?? '',
      machine: member?.machineId ?? '',
      status: member?.status ?? '',
      sessionId: member?.sessionId ?? null,
      avatarSeed,
      identity: seededIdentity(avatarSeed),
      settings
    };
    if (typeof settings?.avatarShape === 'string' && settings.avatarShape) view.identity.shape = settings.avatarShape;
    if (typeof settings?.avatarColor === 'string' && settings.avatarColor) view.identity.color = settings.avatarColor;
    return view;
  }
  // Session config view -> the select controls the workspace renders. An honest
  // empty view (or a failed fetch) is reported as unavailable, never invented.
  // A supported view only advertises controls it can actually fill: an adapter
  // with no model list must not render an empty Model dropdown as "Unavailable".
  function sessionControls(config) {
    if (!config || config.supported !== true) return [{ type: 'status', name: 'Configuration unavailable' }];
    const fields = Array.isArray(config.supportedFields) && config.supportedFields.length ? config.supportedFields : ['model', 'mode'];
    const models = Array.isArray(config.models) ? config.models : [];
    const modes = Array.isArray(config.modes) ? config.modes : [];
    const model = typeof config.model === 'string' ? config.model : '';
    const mode = typeof config.mode === 'string' ? config.mode : '';
    const controls = [];
    if (fields.includes('model') && (models.length || model)) {
      controls.push({
        type: 'select', id: 'model', name: 'Model',
        currentValue: model,
        options: models.map(item => ({ value: item, name: item })),
        readOnly: config.readonly === true
      });
    }
    const modeOptions = modes
      .filter(item => typeof item?.value === 'string' && item.value)
      .map(item => ({ value: item.value, name: item.name || item.value }));
    if (fields.includes('mode') && (modeOptions.length || mode)) {
      controls.push({
        type: 'select', id: 'mode', name: 'Mode',
        currentValue: mode,
        options: modeOptions,
        readOnly: config.readonly === true
      });
    }
    return controls;
  }
  function applyIdentity(member) {
    if (!member || typeof member !== 'object') return false;
    let changed = false;
    if (typeof member.avatarShape === 'string' && member.avatarShape && member.avatarShape !== identity.shape) { identity.shape = member.avatarShape; changed = true; }
    if (typeof member.avatarColor === 'string' && member.avatarColor && member.avatarColor !== identity.color) { identity.color = member.avatarColor; changed = true; }
    if (!changed) return false;
    state.identity = { ...identity };
    state.rows = (state.rows ?? []).map(item => ({
      ...item,
      identity: { ...identity },
      members: Array.isArray(item.members)
        ? item.members.map(m => m.id === 'human' ? { ...m, identity: { ...identity } } : m)
        : item.members
    }));
    if (Array.isArray(state.members)) {
      state.members = state.members.map(m => m.id === 'human' ? { ...m, identity: { ...identity } } : m);
    }
    return true;
  }
  async function loadIdentity() {
    const member = await request('/api/v1/members/human');
    if (applyIdentity(member)) publish();
  }
  async function refresh() {
    const current = ++generation;
    const previousSelection = state.selection;
    const tab = state.tab;
    const sessionsPath = state.sessionArchiveFilter === 'archived'
      ? '/api/v1/sessions?archived=true'
      : state.sessionArchiveFilter === 'all'
        ? '/api/v1/sessions?archived=all'
        : '/api/v1/sessions';
    const [sessions, threads, hostsResp] = await Promise.all([
      request(sessionsPath),
      request('/api/v1/threads'),
      request('/api/v1/hosts').catch(() => null)
    ]);
    if (current !== generation) return;
    const machineMap = new Map();
    for (const host of Array.isArray(hostsResp?.hosts) ? hostsResp.hosts : []) {
      if (!host?.hostId) continue;
      machineMap.set(host.hostId, {
        machineId: host.hostId,
        title: host.displayName || host.hostId,
        reachable: host.reachable !== false,
        isThisHost: Boolean(host.isThisHost),
        sessionCount: 0
      });
    }
    for (const s of sessions) {
      const m = s.machineId || 'local';
      const existing = machineMap.get(m);
      if (existing) existing.sessionCount += 1;
      else machineMap.set(m, { machineId: m, title: m, reachable: true, isThisHost: m === 'local', sessionCount: 1 });
    }
    const machines = [...machineMap.values()].sort((a, b) => Number(b.isThisHost) - Number(a.isThisHost) || a.machineId.localeCompare(b.machineId));
    collections = { sessions, threads, machines };
    const visibleItems = tab === 'threads'
      ? visibleThreads(collections.threads, state.threadKindFilter)
      : collections[tab];
    let rows = visibleItems.map(x => row(x, tab));
    let selection = state.selection;
    if (!rows.some(x => x.id === selection)) selection = rows[0]?.id ?? null;
    let turns = [], messages = [], progress = { goal: null, todos: [] };
    let config = null, attachments = [], members = [], bindings = [], viewError = null;
    let sessionQueue = null, sessionGitStatus = null;
    let machineUsage = null, machineSessions = null;
    if (selection && tab === 'sessions') {
      const [history, sessionProgress, queueResp, gitResp] = await Promise.all([
        request(`/api/v1/sessions/${enc(selection)}/history`),
        request(`/api/v1/sessions/${enc(selection)}/progress`),
        request(`/api/v1/sessions/${enc(selection)}/queue`).catch(() => null),
        request(`/api/v1/sessions/${enc(selection)}/git`).catch(() => null)
      ]);
      turns = (history ?? []).map(turn);
      progress = sessionProgress ?? progress;
      sessionQueue = Array.isArray(queueResp?.items)
        ? queueResp.items.map(item => ({
            id: item.itemId || item.id,
            itemId: item.itemId || item.id,
            text: item.text,
            position: item.position,
            state: item.state || 'pending'
          }))
        : null;
      sessionGitStatus = gitResp && gitResp.isGitRepo ? gitResp : null;
      try {
        config = await request(`/api/v1/sessions/${enc(selection)}/config`);
      } catch (error) {
        viewError = error.message || String(error);
      }
      if (config?.capabilities?.attachments === true) {
        try {
          attachments = (await request(`/api/v1/sessions/${enc(selection)}/attachments`))?.attachments ?? [];
        } catch (error) {
          viewError ??= error.message || String(error);
        }
      }
    } else if (selection && tab === 'threads') {
      messages = ((await request(`/api/v1/threads/${enc(selection)}/messages`)) ?? []).map(m => ({ ...m, attachments: [] }));
      try {
        members = normalizeThreadMembersList(((await request(`/api/v1/threads/${enc(selection)}/members`))?.members ?? []).map(memberView));
      } catch (error) {
        members = normalizeThreadMembersList([]);
        viewError = error.message || String(error);
      }
      try {
        bindings = (await request(`/api/v1/threads/${enc(selection)}/bindings`))?.bindings ?? [];
      } catch (error) {
        viewError ??= error.message || String(error);
      }
      rows = visibleItems.map(x => row(x, tab, x.threadId === selection ? members : null));
    } else if (selection && tab === 'machines') {
      [machineUsage, machineSessions] = await Promise.all([
        request(`/api/v1/machines/${enc(selection)}/usage`).catch(() => null),
        request(`/api/v1/machines/${enc(selection)}/sessions`).catch(() => null)
      ]);
    }
    if (current !== generation) return;
    const selected = visibleItems.find(x => row(x, tab).id === selection);
    const bound = new Set(members.map(member => member.sessionId).filter(Boolean));
    const threadKanbanCards = selection && tab === 'threads'
      ? ((await request(`/api/v1/threads/${enc(selection)}/kanban`).catch(() => null))?.cards ?? [])
      : [];
    const candidates = tab === 'threads' ? sessions.filter(item => !bound.has(item.sessionId)) : [];
    const availableThreadSessions = sessions.map(item => ({
      sessionId: item.sessionId,
      title: item.title || item.sessionId,
      agentType: item.agentType || 'agent',
      machineId: item.machineId || 'local',
      status: item.status || 'idle',
      identity: seededIdentity(item.sessionId)
    }));
    if (viewError) state.error = viewError;
    Object.assign(state, { rows, selection, title: selected?.title || selected?.name || 'Pharos', turns, messages,
      goal: progress?.goal ?? null, todos: progress?.todos ?? [],
      detail: selected ? {
        sessionID: selected.sessionId || '', agent: selected.agentType || '', host: selected.machineId || '', status: selected.status || '',
        workspace: selected.workspacePath || selected.projectPath || '',
        model: typeof config?.model === 'string' ? config.model : '',
        mode: typeof config?.mode === 'string' ? config.mode : '',
        models: Array.isArray(config?.models) ? config.models : []
      } : null,
      // Only a selected Session has configuration. With an empty Session list
      // there is nothing to report — an "unavailable" notice there would be a
      // false alarm, not an honest status.
      sessionConfiguration: tab === 'sessions' && selection ? sessionControls(config) : [],
      supportsTextAttachments: tab === 'sessions' && config?.capabilities?.attachments === true,
      capabilities: tab === 'sessions' ? (config?.capabilities ?? {}) : {},
      attachments: tab === 'sessions' ? attachments : [],
      sessionQueue: tab === 'sessions' ? sessionQueue : null,
      sessionGitStatus: tab === 'sessions' ? sessionGitStatus : null,
      sessionGitResult: tab === 'sessions' && state.selection === previousSelection ? state.sessionGitResult : null,
      members: tab === 'threads' ? members : [],
      threadBindings: tab === 'threads' ? bindings : [],
      threadKanbanCards,
      threadJoinPrompt: tab === 'threads' && state.selection === previousSelection ? (state.threadJoinPrompt ?? null) : null,
      threadBindingCandidates: candidates,
      availableThreadSessions,
      canBindThreadSession: tab === 'threads',
      projectInventoryLoaded: true,
      machineUsage: tab === 'machines' ? machineUsage : null,
      machineInventoryStale: tab === 'machines' && Boolean(machineSessions?.inventoryStale),
      machineStaleProviders: tab === 'machines' && Array.isArray(machineSessions?.staleProviders) ? machineSessions.staleProviders : [],
      machineResumeHint: tab === 'machines' ? (state.selection === selection ? state.machineResumeHint ?? null : null) : null,
      projectSessions: tab === 'machines' && selection
        ? (Array.isArray(machineSessions?.sessions) ? machineSessions.sessions : sessions.filter(s => (s.machineId || 'local') === selection))
        : [] });
    syncApproval();
    syncQuestion();
    if (state.selection !== previousSelection) { await loadInteractions(); await loadAnswered(); await loadAnsweredQuestions(); }
    syncAnswered();
    syncApproval();
    publish();
  }
  // The DSH approval card sends `answers` as {questionId: [selected values]} and
  // merges free text into that list. Rebuild the contract's
  // [{questionId, selected, text?}] using the approval's own question metadata.
  function questionnaireAnswers(payload) {
    const answers = payload.answers && typeof payload.answers === 'object' ? payload.answers : {};
    const approval = (state.pendingApprovals ?? []).find(item => item.approvalId === payload.approvalId) ?? state.approval;
    const questions = Array.isArray(approval?.kind?.questions) ? approval.kind.questions : [];
    const result = [];
    for (const [questionId, values] of Object.entries(answers)) {
      if (!Array.isArray(values) || !values.length) continue;
      const question = questions.find(item => item?.id === questionId);
      const options = Array.isArray(question?.options) ? question.options : null;
      const selected = [];
      let text = '';
      for (const value of values) {
        if (typeof value !== 'string' || !value) continue;
        if (options && options.includes(value)) selected.push(value);
        else if (!options || !options.length || question?.allowsFreeText || question?.isSecret) text = value;
        else selected.push(value);
      }
      const answer = { questionId, selected };
      if (text) answer.text = text;
      result.push(answer);
    }
    return result;
  }
  function extractThreadMentionTargets(text, members) {
    const list = Array.isArray(members) ? members : [];
    const tokens = [];
    for (const word of String(text ?? '').split(/\s+/)) {
      const cleaned = word.replace(/^[[({'"`]+/, '');
      if (!cleaned.startsWith('@')) continue;
      const token = cleaned.slice(1).replace(/[,.:;!?\])}'"`]+$/, '');
      if (token) tokens.push(token);
    }
    if (!tokens.length) return [];
    const lowerTokens = tokens.map(t => t.toLowerCase());
    if (lowerTokens.includes('all') || lowerTokens.includes('everyone')) {
      return list.map(m => m.id).filter(id => id && id !== 'human');
    }
    const targets = [];
    for (const token of lowerTokens) {
      for (const member of list) {
        if (!member?.id || member.id === 'human') continue;
        const id = String(member.id).toLowerCase();
        const name = String(member.name ?? '').toLowerCase();
        const exact = id === token || name === token;
        const base = !token.includes('@') && (id.split('@')[0] === token || name.split('@')[0] === token);
        if ((exact || base) && !targets.includes(member.id)) targets.push(member.id);
      }
    }
    return targets;
  }
  async function sendMessage(payload) {
    if (payload.tab === 'sessions' && !payload.steer && String(payload.text ?? '').trimStart().startsWith('/')) unavailable('Session commands');
    const files = Array.isArray(payload.files) ? payload.files : [];
    const body = { text: payload.text };
    if (payload.tab === 'threads') {
      const targetMemberIds = extractThreadMentionTargets(payload.text, state.members);
      if (targetMemberIds.length) body.targetMemberIds = targetMemberIds;
    }
    if (payload.requestID && !payload.steer) {
      if (payload.tab === 'sessions') body.requestId = payload.requestID;
      else if (payload.tab === 'threads') body.idempotencyKey = payload.requestID;
    }
    if (files.length) {
      if (payload.tab !== 'sessions' || payload.steer) unavailable('Session attachments');
      if (state.supportsTextAttachments !== true) throw new Error('Attachments are unavailable for this Session: the adapter does not advertise attachment support');
      const attachmentIds = [];
      for (const file of files) {
        const uploaded = await request(`/api/v1/sessions/${enc(payload.id)}/attachments`, {
          filename: file?.name ?? '',
          contentType: attachmentContentType(file),
          dataBase64: file?.data ?? ''
        });
        if (!uploaded?.attachmentId) throw new Error('Attachment upload did not return an attachmentId');
        attachmentIds.push(uploaded.attachmentId);
      }
      body.attachmentIds = attachmentIds;
    }
    state.error = null;
    const suffix = payload.tab === 'threads' ? 'threads' : 'sessions';
    const endpoint = payload.steer ? 'steer' : 'messages';
    await request(`/api/v1/${suffix}/${enc(payload.id)}/${endpoint}`, body);
    state.submissionResults = { [payload.id]: { requestID: payload.requestID, accepted: true } };
    await refresh();
  }
  // Build the question-family answers [{questionId, selected, text?}] from the
  // {questionId: [values]} shape the card submits. Secret values stay in this
  // request body only and are never copied into an answered summary.
  function questionAnswers(question, payload) {
    const values = payload.answers && typeof payload.answers === 'object' ? payload.answers : {};
    const result = [];
    for (const item of Array.isArray(question?.questions) ? question.questions : []) {
      const raw = Array.isArray(values[item.id]) ? values[item.id] : [];
      if (!raw.length) continue;
      if (raw.length === 1 && raw[0] === '' && item.valueSchema?.type === 'string') {
        result.push({ questionId: item.id, selected: [], text: '' });
        continue;
      }
      if (raw.length === 1 && raw[0] === '' && item.valueSchema?.type === 'array') {
        result.push({ questionId: item.id, selected: [] });
        continue;
      }
      const options = Array.isArray(item.options) ? item.options.map(option => option?.label ?? option?.id ?? option) : [];
      const selected = [];
      let text = '';
      for (const value of raw) {
        if (typeof value !== 'string' || !value) continue;
        if (item.secret || !options.includes(value)) text = value;
        else selected.push(value);
      }
      const answer = { questionId: item.id, selected };
      if (text) answer.text = text;
      result.push(answer);
    }
    return result;
  }
  async function resolveQuestion(payload) {
    const question = (state.pendingQuestions ?? []).find(item => item.requestId === payload.requestId) ?? state.question;
    if (!question?.requestId) return;
    const outcomes = { allowed_once: 'accepted', allowed_session: 'accepted', allowed_always: 'accepted', skipped: 'skipped', cancelled: 'cancelled', rejected: 'cancelled' };
    const outcome = outcomes[payload.choice] ?? 'accepted';
    const answers = questionAnswers(question, payload);
    const body = { outcome, answers, notes: payload.notes ?? null };
    if (typeof window.crypto?.randomUUID === 'function') body.clientRequestId = window.crypto.randomUUID();
    state.error = null;
    // Optimistically remove the card; a failed dispatch restores it below.
    removeQuestion(question.requestId);
    syncQuestion();
    publish();
    try {
      await request(`/api/v1/sessions/${enc(question.sessionId)}/questions/${enc(question.requestId)}/resolve`, body);
      await loadAnsweredQuestions();
      syncQuestion();
      publish();
      await refresh();
    } catch (error) {
      // 409 alreadyResolved means another tab answered first: the card is done.
      if (error?.status === 409) {
        await loadAnsweredQuestions().catch(() => {});
        syncQuestion();
        publish();
        return;
      }
      // The delivery failed: keep the question answerable and retry.
      upsertQuestion(question);
      syncQuestion();
      throw error;
    }
  }
  async function dismissStaleQuestion(payload) {
    const question = (state.pendingQuestions ?? []).find(item => item.requestId === payload.requestId);
    if (!question || question.answerable !== false) return;
    await request(`/api/v1/sessions/${enc(question.sessionId)}/questions/${enc(question.requestId)}/dismiss`, {}, 'POST');
    removeQuestion(question.requestId);
    syncQuestion();
    await refresh();
  }
  async function resolveApproval(payload) {
    const decisions = { allowed_once: 'allowedOnce', allowed_session: 'allowedSession', allowed_always: 'allowedAlways', rejected: 'rejected', cancelled: 'cancelled', skipped: 'skipped' };
    const decision = decisions[payload.choice];
    if (!decision) unavailable('Approval choice');
    const approval = (state.pendingApprovals ?? []).find(item => item.approvalId === payload.approvalId) ?? state.approval;
    const answers = questionnaireAnswers(payload);
    const body = { approvalId: payload.approvalId, decision };
    if (answers.length) body.questionnaireAnswers = answers;
    state.error = null;
    // Optimistically replace the pending card with a redacted "answered" card.
    // noteAnswered copies only non-secret values; the secret never leaves the
    // request body.
    if (approval) noteAnswered(approval, payload);
    removeApproval(payload.approvalId);
    syncApproval();
    publish();
    try {
      await request(`/api/v1/sessions/${enc(payload.sessionId)}/approval`, body);
      await loadAnswered();
      syncApproval();
      publish();
      await refresh();
    } catch (error) {
      // The delivery failed: keep the approval answerable and drop the
      // optimistic answered card.
      dropAnswered(payload.approvalId);
      if (approval) upsertApproval(approval);
      syncApproval();
      throw error;
    }
  }
  async function updateConfiguration(action, payload) {
    const field = action === 'sessionConfig' ? payload.configId : action;
    if (field !== 'model' && field !== 'mode') throw new Error(`Unsupported Session configuration field: ${String(field)}`);
    const value = payload.value;
    if (typeof value !== 'string' || !value) throw new Error(`Choose a ${field} value first`);
    if (field === 'mode' && value !== 'safe' && value !== 'yolo') throw new Error(`Unsupported Session mode: ${value}`);
    state.error = null;
    state.configurationInFlight = true;
    publish();
    try {
      await request(`/api/v1/sessions/${enc(payload.id)}/config`, { [field]: value }, 'PATCH');
    } finally {
      state.configurationInFlight = false;
      publish();
    }
    await refresh();
  }
  async function bindThreadSession(payload) {
    const nickname = String(payload.nickname ?? '').trim();
    const sessionId = typeof payload.sessionId === 'string' ? payload.sessionId : '';
    if (!sessionId || !nickname) throw new Error('Choose a Session and a member name before binding');
    state.error = null;
    state.threadBindingInFlight = true;
    publish();
    try {
      await request(`/api/v1/threads/${enc(payload.id)}/bindings/${enc(nickname)}`, { sessionId }, 'PUT');
    } finally {
      state.threadBindingInFlight = false;
      publish();
    }
    await refresh();
  }
  async function updateIdentity(action, payload) {
    const next = action === 'resetAvatar'
      ? { ...defaultIdentity }
      : {
          shape: typeof payload.shape === 'string' && payload.shape ? payload.shape : identity.shape,
          color: typeof payload.color === 'string' && payload.color ? payload.color : identity.color
        };
    state.error = null;
    const saved = await request('/api/v1/members/human', { avatarShape: next.shape, avatarColor: next.color }, 'PATCH');
    // The PATCH response is authoritative when it carries the persisted values.
    identity.shape = typeof saved?.avatarShape === 'string' && saved.avatarShape ? saved.avatarShape : next.shape;
    identity.color = typeof saved?.avatarColor === 'string' && saved.avatarColor ? saved.avatarColor : next.color;
    state.identity = { ...identity };
    state.rows = (state.rows ?? []).map(item => ({ ...item, identity: { ...identity } }));
    publish();
  }
  function nextIdempotencyKey(prefix) {
    lifecycleOpSeq += 1;
    return `${prefix}-${Date.now()}-${lifecycleOpSeq}`;
  }
  function rowTitle(sessionId) {
    return collections.sessions.find(item => item.sessionId === sessionId)?.title
      || state.rows?.find(item => item.id === sessionId)?.title
      || sessionId;
  }
  function clearArchivedToast() {
    if (archivedToastTimer !== null) {
      clearTimeout(archivedToastTimer);
      archivedToastTimer = null;
    }
    state.archivedToast = null;
  }
  function showArchivedToast(sessionId, title) {
    clearArchivedToast();
    state.archivedToast = { sessionId, title: title || rowTitle(sessionId) };
    archivedToastTimer = setTimeout(() => {
      archivedToastTimer = null;
      if (state) {
        state.archivedToast = null;
        publish();
      }
    }, 6000);
  }
  async function archiveSession(payload = {}) {
    const id = payload.id || state.selection;
    if (!id) return;
    state.error = null;
    try {
      await request(`/api/v1/sessions/${enc(id)}/archive`, {
        idempotencyKey: nextIdempotencyKey('archive'),
        stopActivity: Boolean(payload.stopActivity)
      }, 'POST');
      state.lifecycleConfirmModal = null;
      showArchivedToast(id, payload.title || rowTitle(id));
      if (state.sessionArchiveFilter === 'active' && state.selection === id) state.selection = null;
      await refresh();
    } catch (error) {
      if (!payload.stopActivity && (error.code === 'sessionActive' || error.status === 409)) {
        state.error = null;
        state.lifecycleConfirmModal = {
          kind: 'archive-active',
          sessionId: id,
          title: payload.title || rowTitle(id)
        };
        publish();
        return;
      }
      throw error;
    }
  }
  async function restoreSession(payload = {}) {
    const id = payload.id || state.archivedToast?.sessionId || state.selection;
    if (!id) return;
    state.error = null;
    clearArchivedToast();
    await request(`/api/v1/sessions/${enc(id)}/restore`, {
      idempotencyKey: nextIdempotencyKey('restore')
    }, 'POST');
    await refresh();
  }
  async function confirmLifecycleModal() {
    const modal = state.lifecycleConfirmModal;
    if (!modal) return;
    if (modal.kind === 'archive-active') {
      await archiveSession({ id: modal.sessionId, title: modal.title, stopActivity: true });
      return;
    }
    if (modal.kind === 'delete') {
      state.error = null;
      await request(`/api/v1/sessions/${enc(modal.sessionId)}`, {
        idempotencyKey: nextIdempotencyKey('delete'),
        stopActivity: true,
        confirmSessionId: modal.sessionId
      }, 'DELETE');
      state.lifecycleConfirmModal = null;
      if (state.archivedToast?.sessionId === modal.sessionId) clearArchivedToast();
      if (state.selection === modal.sessionId) state.selection = null;
      await refresh();
    }
  }
  async function loadHostAgentsAndFs(hostId, dirPath) {
    const [agentResp, fsListing] = await Promise.all([
      request(`/api/v1/hosts/${enc(hostId)}/agents`),
      request(`/api/v1/hosts/${enc(hostId)}/fs${dirPath ? `?path=${enc(dirPath)}` : ''}`).catch(() => null)
    ]);
    const agents = Array.isArray(agentResp?.agents) ? [...agentResp.agents] : [];
    const localHost = state.newSessionModal?.hosts?.some(host => host.hostId === hostId && host.isThisHost);
    if (localHost) {
      const configured = await request('/api/v1/agent-instances').catch(() => null);
      for (const instance of configured?.instances ?? []) {
        agents.push({ provider: `acp:${instance.id}`, displayName: `ACP · ${instance.id}`, installed: true, loggedIn: null });
      }
    }
    const usable = agents.find(agent => agent.installed && (agent.loggedIn === true || agent.loggedIn == null));
    if (!state.newSessionModal) return;
    state.newSessionModal = {
      ...state.newSessionModal,
      selectedHostId: hostId,
      agents,
      selectedProvider: agents.some(agent => agent.provider === state.newSessionModal.selectedProvider && agent.installed)
        ? state.newSessionModal.selectedProvider
        : (usable?.provider || agents[0]?.provider || ''),
      currentDir: fsListing?.path ?? dirPath ?? state.newSessionModal.currentDir ?? '',
      dirCrumbs: fsListing?.crumbs ?? [],
      dirEntries: fsListing?.entries ?? [],
      loading: false,
      error: null
    };
  }
  async function openNewSessionModal() {
    state.newSessionModal = {
      open: true, hosts: [], selectedHostId: 'local', agents: [], selectedProvider: '',
      targetKind: 'directory', currentDir: '', dirCrumbs: [], dirEntries: [],
      worktrees: [], repoPath: '', baseBranch: '', branchName: '', permissionPreset: 'safe',
      loading: true, error: null
    };
    publish();
    try {
      const hostResp = await request('/api/v1/hosts');
      const hosts = Array.isArray(hostResp?.hosts) ? hostResp.hosts : [];
      const hostId = hosts.find(host => host.isThisHost)?.hostId || hosts[0]?.hostId || 'local';
      if (!state.newSessionModal) return;
      state.newSessionModal = { ...state.newSessionModal, hosts, selectedHostId: hostId };
      await loadHostAgentsAndFs(hostId);
    } catch (error) {
      if (state.newSessionModal) state.newSessionModal = { ...state.newSessionModal, loading: false, error: error.message || String(error) };
    }
    publish();
  }
  async function createNewSession(payload = {}) {
    const modal = state.newSessionModal;
    if (!modal) return;
    const hostId = payload.hostId || modal.selectedHostId;
    const provider = payload.provider || modal.selectedProvider;
    const targetKind = payload.targetKind || modal.targetKind || 'directory';
    const target = targetKind === 'worktree'
      ? {
        kind: 'worktree',
        repo: payload.repoPath ?? modal.repoPath ?? modal.currentDir,
        ...(payload.baseBranch || modal.baseBranch ? { baseBranch: payload.baseBranch || modal.baseBranch } : {}),
        ...(payload.branchName || modal.branchName ? { branchName: payload.branchName || modal.branchName } : {})
      }
      : { kind: 'directory', path: payload.path ?? modal.currentDir };
    state.newSessionModal = { ...modal, loading: true, error: null };
    publish();
    try {
      const created = await request('/api/v1/sessions', {
        hostId,
        provider: provider.startsWith('acp:') ? 'acp' : provider,
        ...(provider.startsWith('acp:') ? { providerInstanceId: provider.slice(4) } : {}),
        permissionPreset: payload.permissionPreset || modal.permissionPreset || 'safe',
        ...(payload.model ? { model: payload.model } : {}),
        target
      }, 'POST');
      state.newSessionModal = null;
      state.tab = 'sessions';
      if (created?.sessionId) state.selection = created.sessionId;
      await refresh();
    } catch (error) {
      if (state.newSessionModal) state.newSessionModal = { ...state.newSessionModal, loading: false, error: error.message || String(error) };
      publish();
    }
  }
  async function openNewThreadModal() {
    let sessions = Array.isArray(collections.sessions) ? collections.sessions : [];
    if (!sessions.length) {
      try { sessions = (await request('/api/v1/sessions')) ?? []; } catch { sessions = []; }
    }
    const availableSessions = sessions.map(item => ({
      sessionId: item.sessionId,
      title: item.title || item.sessionId,
      agentType: item.agentType || 'agent',
      machineId: item.machineId || 'local',
      status: item.status || 'idle',
      identity: seededIdentity(item.sessionId)
    }));
    state.newThreadModal = {
      open: true,
      title: '',
      selectedSessionIds: [],
      availableSessions,
      submitting: false,
      error: null
    };
    publish();
  }
  function deriveThreadMemberBindings(selectedSessionIds, availableSessions) {
    const byId = new Map((availableSessions ?? []).map(item => [item.sessionId, item]));
    const used = new Set(['human']);
    const bindings = [];
    for (const sessionId of selectedSessionIds) {
      const session = byId.get(sessionId);
      const rawAgent = String(session?.agentType || 'agent').toLowerCase().replace(/[^A-Za-z0-9_-]+/g, '-');
      const rawMachine = String(session?.machineId || 'local').toLowerCase().replace(/[^A-Za-z0-9_-]+/g, '-');
      let candidate = `${rawAgent || 'agent'}@${rawMachine || 'local'}`.slice(0, 34);
      if (used.has(candidate)) {
        let index = 2;
        while (used.has(`${candidate}-${index}`.slice(0, 40))) index += 1;
        candidate = `${candidate}-${index}`.slice(0, 40);
      }
      used.add(candidate);
      bindings.push({ member: candidate, sessionId });
    }
    return bindings;
  }
  async function createNewThread(payload = {}) {
    const modal = state.newThreadModal;
    const availableSessions = modal?.availableSessions ?? state.availableThreadSessions ?? collections.sessions ?? [];
    const selectedSessionIds = Array.isArray(payload.sessionIds)
      ? payload.sessionIds
      : (modal?.selectedSessionIds ?? []);
    const bindings = deriveThreadMemberBindings(selectedSessionIds, availableSessions);
    const memberIds = normalizeThreadMemberIds(bindings.map(item => item.member));
    const rawTitle = String(payload.title ?? modal?.title ?? '').trim();
    const fallbackSlug = bindings.length <= 1
      ? `dm-${bindings[0]?.member || 'chat'}`
      : `group-${bindings.slice(0, 2).map(b => b.member).join('-')}`;
    const threadId = (rawTitle || fallbackSlug).replace(/[\s/]+/g, '-').slice(0, 120);
    if (!threadId) return;
    if (state.newThreadModal) {
      state.newThreadModal = { ...state.newThreadModal, submitting: true, error: null };
      publish();
    }
    try {
      const created = await request('/api/v1/threads', { threadId, memberIds }, 'POST');
      const targetThreadId = created?.threadId || threadId;
      for (const binding of bindings) {
        await request(`/api/v1/threads/${enc(targetThreadId)}/bindings/${enc(binding.member)}`, { sessionId: binding.sessionId }, 'PUT');
      }
      state.newThreadModal = null;
      state.tab = 'threads';
      state.threadKindFilter = 'all';
      state.selection = targetThreadId;
      await refresh();
    } catch (error) {
      if (state.newThreadModal) {
        state.newThreadModal = { ...state.newThreadModal, submitting: false, error: error.message || String(error) };
      }
      publish();
    }
  }
  async function lifecycle(action, payload) {
    state.error = null;
    await request(`/api/v1/sessions/${enc(payload.id)}/${action}`, undefined, 'POST');
    await refresh();
  }
  function applyQueueResponse(sessionId, resp) {
    if (sessionId && state.selection === sessionId && state.tab === 'sessions' && Array.isArray(resp?.items)) {
      state.sessionQueue = resp.items.map(item => ({
        id: item.itemId || item.id,
        itemId: item.itemId || item.id,
        text: item.text,
        position: item.position,
        state: item.state || 'pending'
      }));
    }
    publish();
  }
  async function handleQueueAction(action, payload) {
    const id = payload.id || state.selection;
    if (!id) return;
    state.error = null;
    if (action === 'enqueueSessionPrompt') {
      const resp = await request(`/api/v1/sessions/${enc(id)}/queue`, { text: payload.text }, 'POST');
      state.submissionResults = { [id]: { requestID: payload.requestID, accepted: true } };
      applyQueueResponse(id, resp);
    } else if (action === 'updateSessionQueueItem') {
      const body = {};
      if (payload.text !== undefined) body.text = payload.text;
      if (payload.action !== undefined) body.action = payload.action;
      const resp = await request(`/api/v1/sessions/${enc(id)}/queue/${enc(payload.itemId)}`, body, 'PATCH');
      applyQueueResponse(id, resp);
    } else if (action === 'deleteSessionQueueItem') {
      const resp = await request(`/api/v1/sessions/${enc(id)}/queue/${enc(payload.itemId)}`, undefined, 'DELETE');
      applyQueueResponse(id, resp);
    } else if (action === 'drainSessionQueue') {
      const resp = await request(`/api/v1/sessions/${enc(id)}/queue/drain`, {}, 'POST');
      applyQueueResponse(id, resp);
    } else if (action === 'reconcileSessionQueueItem') {
      const resp = await request(`/api/v1/sessions/${enc(id)}/queue/${enc(payload.itemId)}/reconcile`, { resolution: payload.resolution }, 'POST');
      applyQueueResponse(id, resp);
    }
  }
  async function handleGitAction(action, payload) {
    const id = payload.id || state.selection;
    if (!id) return;
    state.error = null;
    if (action === 'commitSessionGit') {
      const resp = await request(`/api/v1/sessions/${enc(id)}/git/commit`, {
        message: payload.message,
        stageAll: payload.stageAll !== false
      }, 'POST');
      state.sessionGitResult = { kind: 'commit', ...resp };
      await refresh();
    } else if (action === 'pushSessionGit') {
      const resp = await request(`/api/v1/sessions/${enc(id)}/git/push`, {
        remote: payload.remote || undefined,
        setUpstream: payload.setUpstream !== false
      }, 'POST');
      state.sessionGitResult = { kind: 'push', ...resp };
      await refresh();
    } else if (action === 'createSessionPr') {
      const resp = await request(`/api/v1/sessions/${enc(id)}/git/pr`, {
        title: payload.title || undefined,
        body: payload.body || undefined
      }, 'POST');
      state.sessionGitResult = { kind: 'pr', ...resp };
      publish();
    } else if (action === 'deleteSessionWorktree') {
      const suffix = payload.force ? '?force=true' : '';
      const resp = await request(`/api/v1/sessions/${enc(id)}/worktree${suffix}`, undefined, 'DELETE');
      state.sessionGitResult = { kind: 'worktree', ...resp };
      await refresh();
    }
  }
  async function refreshMachineUsage(payload = {}) {
    const id = payload.id || state.selection;
    if (!id) return;
    state.machineUsageRefreshing = true;
    publish();
    try {
      const fresh = await request(`/api/v1/machines/${enc(id)}/usage?refresh=1`);
      if (state.tab === 'machines' && state.selection === id) state.machineUsage = fresh;
    } finally {
      state.machineUsageRefreshing = false;
      publish();
    }
  }
  async function handleKanbanAndThreadAction(action, payload = {}) {
    const id = payload.id || state.selection;
    if (!id) return;
    if (action === 'createKanbanCard') {
      const title = String(payload.title ?? '').trim();
      if (!title) return;
      await request(`/api/v1/threads/${enc(id)}/kanban`, {
        title,
        ...(payload.status ? { status: payload.status } : {}),
        ...(payload.assigneeMemberId ? { assigneeMemberId: payload.assigneeMemberId } : {}),
        ...(payload.blockerReason ? { blockerReason: payload.blockerReason } : {})
      }, 'POST');
      await refresh();
    } else if (action === 'updateKanbanCard') {
      if (!payload.cardId) return;
      const body = {};
      if (payload.title !== undefined) body.title = payload.title;
      if (payload.status !== undefined) body.status = payload.status;
      if (payload.assigneeMemberId !== undefined) body.assigneeMemberId = payload.assigneeMemberId;
      if (payload.sessionId !== undefined) body.sessionId = payload.sessionId;
      if (payload.blockerReason !== undefined) body.blockerReason = payload.blockerReason;
      if (payload.position !== undefined) body.position = payload.position;
      await request(`/api/v1/threads/${enc(id)}/kanban/${enc(payload.cardId)}`, body, 'PATCH');
      await refresh();
    } else if (action === 'deleteKanbanCard') {
      if (!payload.cardId) return;
      await request(`/api/v1/threads/${enc(id)}/kanban/${enc(payload.cardId)}`, undefined, 'DELETE');
      await refresh();
    } else if (action === 'dispatchSuperAgent') {
      const objective = String(payload.objective ?? '').trim();
      if (!objective) return;
      state.threadSuperAgentInFlight = true;
      publish();
      try {
        const rounds = Math.min(5, Math.max(1, Number(payload.maxRounds) || 2));
        await request(`/api/v1/threads/${enc(id)}/superagent/dispatch`, {
          objective,
          maxRounds: rounds,
          ...(Array.isArray(payload.tasks) && payload.tasks.length ? { tasks: payload.tasks } : {})
        }, 'POST');
        await refresh();
      } finally {
        state.threadSuperAgentInFlight = false;
        publish();
      }
    } else if (action === 'copyThreadJoinPrompt') {
      const origin = typeof location !== 'undefined' && location.origin && location.origin !== 'null'
        ? location.origin
        : 'http://127.0.0.1:18790';
      const memberId = String(payload.memberId ?? '').trim() || 'external-agent';
      const serverPrompt = await request(
        `/api/v1/threads/${enc(id)}/join-prompt?memberId=${enc(memberId)}&baseUrl=${enc(origin)}`
      ).catch(() => null);
      const prompt = serverPrompt?.prompt
        || `Join Pharos Thread "${id}" as member "${memberId}": POST ${origin}/api/v1/threads/${enc(id)}/members/${enc(memberId)}/join, read GET ${origin}/api/v1/threads/${enc(id)}/members/${enc(memberId)}/messages, ack POST .../ack, reply POST ${origin}/api/v1/threads/${enc(id)}/reply.`;
      if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(prompt).catch(() => {});
      }
      state.threadJoinPrompt = prompt;
      publish();
    } else if (action === 'reconcileThreadDelivery') {
      if (!payload.messageId || !payload.memberId || !payload.state) return;
      await request(
        `/api/v1/threads/${enc(id)}/deliveries/${enc(payload.messageId)}/${enc(payload.memberId)}/reconcile`,
        { state: payload.state, ...(payload.error ? { error: payload.error } : {}) },
        'POST'
      );
      await refresh();
    } else if (action === 'setThreadSuperAgent') {
      await request(`/api/v1/threads/${enc(id)}/superagent`, {
        mode: payload.mode || 'none',
        ...(payload.memberId ? { memberId: payload.memberId } : {}),
        ...(payload.sessionId ? { sessionId: payload.sessionId } : {}),
        ...(payload.hostId ? { hostId: payload.hostId } : {}),
      }, 'PUT');
      await refresh();
    } else if (action === 'bindThreadGitHubRepo') {
      if (!payload.repoId || !payload.fullName) return;
      await request(`/api/v1/threads/${enc(id)}/github/repos`, {
        githubHost: payload.githubHost || 'github.com',
        repoId: String(payload.repoId),
        fullName: String(payload.fullName),
        ...(Array.isArray(payload.allowedEvents) ? { allowedEvents: payload.allowedEvents } : {}),
      }, 'POST');
      await refresh();
    } else if (action === 'unbindThreadGitHubRepo') {
      if (!payload.repoId) return;
      const host = payload.githubHost || 'github.com';
      await request(`/api/v1/threads/${enc(id)}/github/repos/${enc(host)}/${enc(payload.repoId)}`, undefined, 'DELETE');
      await refresh();
    }
  }
  async function dispatch(action, payload = {}) {
    if (bridge) { bridge.postMessage({ action, payload }); return; }
    try {
      if (action === 'selectTab') { state.error = null; state.machineResumeHint = null; state.tab = payload.tab; state.selection = null; await refresh(); }
      else if (action === 'selectRow') { state.error = null; state.machineResumeHint = null; state.selection = payload.id; await refresh(); }
      else if (action === 'openProjectSession') {
        const isLive = collections.sessions.some(item => item.sessionId === payload.sessionId) && payload.provenance !== 'discovered';
        if (isLive) {
          state.machineResumeHint = null;
          state.tab = 'sessions';
          state.selection = payload.sessionId;
          await refresh();
        } else {
          state.machineResumeHint = payload.resumeCommand || `Session ${payload.sessionId} is historical on this machine.`;
          publish();
        }
      }
      else if (action === 'setMachineSessionFilter') {
        state.machineSessionFilter = ['all', 'live', 'discovered'].includes(payload.filter) ? payload.filter : 'all';
        publish();
      }
      else if (action === 'dismissError') { state.error = null; publish(); }
      else if (action === 'setSessionArchiveFilter') { state.error = null; state.sessionArchiveFilter = ['active', 'archived', 'all'].includes(payload.filter) ? payload.filter : 'active'; await refresh(); }
      else if (action === 'setThreadKindFilter') { state.error = null; state.threadKindFilter = ['all', 'direct', 'group'].includes(payload.filter) ? payload.filter : 'all'; await refresh(); }
      else if (action === 'openNewThreadModal') await openNewThreadModal();
      else if (action === 'closeNewThreadModal') { state.newThreadModal = null; publish(); }
      else if (action === 'toggleNewThreadSession') {
        if (state.newThreadModal && payload.sessionId) {
          const current = new Set(state.newThreadModal.selectedSessionIds ?? []);
          if (current.has(payload.sessionId)) current.delete(payload.sessionId);
          else current.add(payload.sessionId);
          state.newThreadModal = {
            ...state.newThreadModal,
            title: payload.title !== undefined ? String(payload.title) : state.newThreadModal.title,
            selectedSessionIds: [...current],
            error: null
          };
          publish();
        }
      }
      else if (action === 'createNewThread') await createNewThread(payload);
      else if (action === 'archiveSession') await archiveSession(payload);
      else if (action === 'restoreSession' || action === 'undoArchiveSession') await restoreSession(payload);
      else if (action === 'dismissArchivedToast') { clearArchivedToast(); publish(); }
      else if (action === 'promptDeleteSession') { state.lifecycleConfirmModal = { kind: 'delete', sessionId: payload.id, title: payload.title || rowTitle(payload.id) }; publish(); }
      else if (action === 'dismissLifecycleModal') { state.lifecycleConfirmModal = null; publish(); }
      else if (action === 'confirmLifecycleModal') await confirmLifecycleModal();
      else if (action === 'openNewSessionModal') await openNewSessionModal();
      else if (action === 'closeNewSessionModal') { state.newSessionModal = null; publish(); }
      else if (action === 'selectNewSessionHost') { if (state.newSessionModal) { state.newSessionModal = { ...state.newSessionModal, loading: true, error: null }; publish(); try { await loadHostAgentsAndFs(payload.hostId); } catch (error) { if (state.newSessionModal) state.newSessionModal = { ...state.newSessionModal, loading: false, error: error.message || String(error) }; } publish(); } }
      else if (action === 'selectNewSessionAgent') { if (state.newSessionModal) { state.newSessionModal = { ...state.newSessionModal, selectedProvider: payload.provider }; publish(); } }
      else if (action === 'setNewSessionTargetKind') { if (state.newSessionModal) { state.newSessionModal = { ...state.newSessionModal, targetKind: payload.targetKind === 'worktree' ? 'worktree' : 'directory' }; publish(); } }
      else if (action === 'browseNewSessionDir') { if (state.newSessionModal) { try { const listing = await request(`/api/v1/hosts/${enc(state.newSessionModal.selectedHostId)}/fs${payload.path ? `?path=${enc(payload.path)}` : ''}`); if (state.newSessionModal) state.newSessionModal = { ...state.newSessionModal, currentDir: listing.path, dirCrumbs: listing.crumbs ?? [], dirEntries: listing.entries ?? [], error: null }; } catch (error) { if (state.newSessionModal) state.newSessionModal = { ...state.newSessionModal, error: error.message || String(error) }; } publish(); } }
      else if (action === 'mkdirNewSessionDir') { if (state.newSessionModal) { const parentPath = payload.parentPath ?? state.newSessionModal.currentDir; const created = await request(`/api/v1/hosts/${enc(state.newSessionModal.selectedHostId)}/fs/mkdir`, { parentPath, name: payload.name }, 'POST'); const nextPath = created?.entry?.path || parentPath; const listing = await request(`/api/v1/hosts/${enc(state.newSessionModal.selectedHostId)}/fs?path=${enc(nextPath)}`).catch(() => null); if (state.newSessionModal) state.newSessionModal = { ...state.newSessionModal, currentDir: listing?.path ?? nextPath, dirCrumbs: listing?.crumbs ?? [], dirEntries: listing?.entries ?? [], error: null }; publish(); } }
      else if (action === 'loadNewSessionWorktrees') { if (state.newSessionModal) { const repoPath = payload.repoPath ?? state.newSessionModal.currentDir; const resp = await request(`/api/v1/hosts/${enc(state.newSessionModal.selectedHostId)}/worktrees?repoPath=${enc(repoPath)}`); const worktrees = Array.isArray(resp?.worktrees) ? resp.worktrees : []; if (state.newSessionModal) state.newSessionModal = { ...state.newSessionModal, repoPath, worktrees, baseBranch: worktrees[0]?.branch || state.newSessionModal.baseBranch || '', error: null }; publish(); } }
      else if (action === 'createNewSession') await createNewSession(payload);
      else if (action === 'send') await sendMessage(payload);
      else if (action === 'resolveApproval') await resolveApproval(payload);
      else if (action === 'resolveQuestion') await resolveQuestion(payload);
      else if (action === 'dismissStaleQuestion') await dismissStaleQuestion(payload);
      else if (action === 'sessionConfig' || action === 'model' || action === 'mode') await updateConfiguration(action, payload);
      else if (action === 'bindThreadSession') await bindThreadSession(payload);
      else if (action === 'avatar' || action === 'resetAvatar') await updateIdentity(action, payload);
      else if (action === 'stop' || action === 'revive') await lifecycle(action, payload);
      else if (action === 'enqueueSessionPrompt' || action === 'updateSessionQueueItem' || action === 'deleteSessionQueueItem' || action === 'drainSessionQueue' || action === 'reconcileSessionQueueItem') await handleQueueAction(action, payload);
      else if (action === 'commitSessionGit' || action === 'pushSessionGit' || action === 'createSessionPr' || action === 'deleteSessionWorktree') await handleGitAction(action, payload);
      else if (action === 'refreshMachineUsage') await refreshMachineUsage(payload);
      else if (action === 'createKanbanCard' || action === 'updateKanbanCard' || action === 'deleteKanbanCard' || action === 'dispatchSuperAgent' || action === 'copyThreadJoinPrompt' || action === 'reconcileThreadDelivery' || action === 'setThreadSuperAgent' || action === 'bindThreadGitHubRepo' || action === 'unbindThreadGitHubRepo') await handleKanbanAndThreadAction(action, payload);
      else unavailable(action);
    } catch (error) {
      if (action === 'send' || action === 'enqueueSessionPrompt') state.submissionResults = { [payload.id]: { requestID: payload.requestID, accepted: false } };
      if (action === 'sessionConfig' || action === 'model' || action === 'mode') state.configurationInFlight = false;
      if (action === 'bindThreadSession') state.threadBindingInFlight = false;
      state.error = error.message || String(error); publish();
    }
  }
  async function refreshLive() {
    try {
      await loadInteractions();
      await loadAnswered();
      await loadAnsweredQuestions();
      await refresh();
    } catch (error) {
      state.error = error.message || String(error);
      publish();
    }
  }
  function scheduleReconnect() {
    if (reconnectTimer !== null) return;
    const delay = reconnectDelay;
    reconnectDelay = Math.min(reconnectDelay * 2, 10000);
    reconnectTimer = setTimeout(() => { reconnectTimer = null; connect(); }, delay);
  }
  function connect() {
    if (bridge || !state) return;
    const current = ++socketGeneration;
    const scheme = location.protocol === 'https:' ? 'wss:' : 'ws:';
    const ws = new WebSocket(`${scheme}//${location.host}/api/v1/events`);
    ws.onopen = () => {
      if (current !== socketGeneration) return;
      reconnectDelay = 200;
      if (state.error === disconnected) state.error = null;
      publish();
      refreshLive();
    };
    ws.onmessage = message => {
      if (current !== socketGeneration) return;
      try {
        const event = JSON.parse(message.data);
        if ((event.eventType === 'approvalRequired' || event.eventType === 'approvalUpdated') && event.approval) {
          upsertApproval(event.approval);
          syncApproval();
          publish();
        } else if (event.eventType === 'approvalWithdrawn' || event.eventType === 'approvalResolved' || event.eventType === 'approval.expired') {
          removeApproval(event.approvalId);
          syncApproval();
          publish();
          if (event.eventType === 'approvalResolved') loadAnswered().catch(() => {}).then(publish);
        } else if (event.eventType === 'question.requested' && event.request) {
          upsertQuestion(event.request);
          syncQuestion();
          publish();
        } else if (event.eventType === 'question.resolved' || event.eventType === 'question.expired') {
          removeQuestion(event.requestId);
          syncQuestion();
          publish();
          if (event.eventType === 'question.resolved') loadAnsweredQuestions().catch(() => {}).then(publish);
        } else if (event.eventType === 'question.pending') {
          loadQuestions().catch(() => {}).then(publish);
        } else if (event.eventType === 'sessionArchived' || event.eventType === 'sessionUnarchived' || event.eventType === 'sessionDeleted') {
          if (event.eventType === 'sessionDeleted' && state.selection === event.sessionId) state.selection = null;
          if (event.eventType !== 'sessionArchived' && state.archivedToast?.sessionId === event.sessionId) clearArchivedToast();
        }
      } catch { state.error = 'Invalid live event received'; publish(); }
      refresh().catch(error => { state.error = error.message; publish(); });
    };
    ws.onclose = () => {
      if (current !== socketGeneration) return;
      state.error = disconnected;
      publish();
      scheduleReconnect();
    };
  }
  function start() {
    if (bridge || !document.getElementById('grok-ui-mockup')) return;
    state = { tab: 'sessions', selection: null, title: 'Pharos', theme: matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light', rows: [], identity: { ...identity }, activity: 'idle', canSend: true, detail: null, turns: [], streamingText: '', reasoningText: '', tools: [], approval: null, pendingApprovals: [], answeredApprovals: [], question: null, pendingQuestions: [], answeredQuestions: [], hitlCapabilities: [], goal: null, todos: [], messages: [], members: [], sessionConfiguration: [], capabilities: {}, supportsTextAttachments: false, configurationInFlight: false, attachments: [], sessionQueue: null, sessionGitStatus: null, sessionGitResult: null, threadBindings: [], threadKanbanCards: [], threadJoinPrompt: null, threadSuperAgentInFlight: false, threadBindingCandidates: [], availableThreadSessions: [], canBindThreadSession: false, threadBindingInFlight: false, sessionArchiveFilter: 'active', threadKindFilter: 'all', machineSessionFilter: 'all', machineUsage: null, machineUsageRefreshing: false, machineInventoryStale: false, machineStaleProviders: [], machineResumeHint: null, archivedToast: null, lifecycleConfirmModal: null, newSessionModal: null, newThreadModal: null, error: null, submissionResults: {} };
    publish();
    loadApprovals().catch(error => { state.error = error.message || String(error); publish(); });
    loadQuestions().catch(error => { state.error = error.message || String(error); publish(); });
    loadIdentity().catch(error => { state.error = error.message || String(error); publish(); });
    refresh().catch(error => { state.error = error.message; publish(); });
    connect();
  }
  window.pharosTransport = Object.freeze({ dispatch, start });
})();
