// One boundary for native WebKit and the Rust HTTP/WS API.
(() => {
  const bridge = window.webkit?.messageHandlers?.pharosBridge;
  let state;
  let collections = { sessions: [], channels: [], machines: [] };
  let generation = 0;
  let socketGeneration = 0;
  let reconnectTimer = null;
  let reconnectDelay = 200;
  let archivedToastTimer = null;
  let lifecycleOpSeq = 0;
  let questionRevision = 0;
  const superAgentRequests = new Map();
  const settledQuestions = new Set();
  function markQuestionSettled(id) {
    if (!id) return;
    settledQuestions.add(id);
    if (settledQuestions.size > 2048) settledQuestions.delete(settledQuestions.values().next().value);
  }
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
  function normalizeChannelMemberIds(raw) {
    const out = ['human'];
    for (const entry of Array.isArray(raw) ? raw : []) {
      const trimmed = String(entry ?? '').trim();
      if (trimmed && !out.includes(trimmed)) out.push(trimmed);
    }
    return out;
  }
  function normalizeChannelMembersList(rawMembers) {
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
  function channelRowMembers(item, activeMembers) {
    const ids = normalizeChannelMemberIds(item?.memberIds);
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
  function conversationRef(value) {
    if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('An explicit chat conversation is required');
    const fields = value.kind === 'channel' ? ['kind', 'channelId'] : value.kind === 'thread' ? ['kind', 'channelId', 'threadId'] : [];
    if (!fields.length || Object.keys(value).length !== fields.length || fields.some(key => typeof value[key] !== 'string' || !value[key].trim())) throw new Error('A chat destination requires exact kind and parent/child IDs');
    return Object.freeze(Object.fromEntries(fields.map(key => [key, value[key]])));
  }
  function conversationKey(value) {
    const scope = conversationRef(value);
    return JSON.stringify(scope.kind === 'thread' ? ['thread', scope.channelId, scope.threadId] : ['channel', scope.channelId]);
  }
  function conversationPath(value) {
    const scope = conversationRef(value);
    const parent = `/api/v1/channels/${enc(scope.channelId)}`;
    return scope.kind === 'thread' ? `${parent}/threads/${enc(scope.threadId)}` : parent;
  }
  function capturedConversation(payload) {
    const scope = conversationRef(payload.conversation);
    if (payload.id && payload.id !== conversationKey(scope)) throw new Error('The selected row does not match its chat conversation');
    return scope;
  }
  function row(item, tab, activeMembers = null) {
    const id = tab === 'sessions' ? item.sessionId : tab === 'channels' ? conversationKey(item.conversation) : item.machineId;
    if (tab === 'channels') {
      const members = channelRowMembers(item, state?.selection === id ? activeMembers : null);
      return { id, title: item.title || id, subtitle: '', conversation: item.conversation, depth: item.conversation.kind === 'thread' ? 1 : 0, unreadCount: item.unreadCount || 0, childCount: item.childCount || 0, status: item.status || 'open', identity: { ...identity }, members };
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
    if (settledQuestions.has(normalized.requestId)) return;
    const target = normalized.scope?.kind === 'server' ? state.serverQuestions : state.pendingQuestions;
    const index = target.findIndex(item => item.requestId === normalized.requestId);
    if (index === -1) target.push(normalized);
    else target[index] = normalized;
  }
  function removeQuestion(requestId) {
    questionRevision++;
    state.pendingQuestions = state.pendingQuestions.filter(item => item.requestId !== requestId);
    state.serverQuestions = state.serverQuestions.filter(item => item.requestId !== requestId);
  }
  function pickQuestion() {
    if (!state.selection) return null;
    const pending = state.pendingQuestions.filter(item => item.sessionId === state.selection);
    pending.sort((a, b) => String(a.createdAt || '').localeCompare(String(b.createdAt || '')));
    return pending[0] ?? null;
  }
  function syncQuestion() { state.question = pickQuestion(); }
  async function loadQuestions() {
    const revision = questionRevision;
    const snapshot = await request('/api/v1/questions?state=pending');
    if (revision !== questionRevision) return loadQuestions();
    const questions = (Array.isArray(snapshot?.questions) ? snapshot.questions : []).map(normalizeQuestion);
    state.serverQuestions = questions.filter(item => item.scope?.kind === 'server');
    state.pendingQuestions = questions.filter(item => item.scope?.kind !== 'server');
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
    const [sessions, channelsResponse, hostsResp] = await Promise.all([
      request(sessionsPath),
      request('/api/v1/channels'),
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
    const channels = Array.isArray(channelsResponse?.channels) ? channelsResponse.channels : [];
    const children = tab === 'channels' ? await Promise.all(channels.map(channel => request(`/api/v1/channels/${enc(channel.channelId)}/threads`))) : [];
    if (current !== generation) return;
    const allChatItems = channels.flatMap((channel, index) => [
      { ...channel, childCount: children[index]?.threads?.length || 0, conversation: conversationRef({ kind: 'channel', channelId: channel.channelId }) },
      ...(Array.isArray(children[index]?.threads) ? children[index].threads : []).map(thread => ({ ...thread, memberIds: thread.participantIds, conversation: conversationRef({ kind: 'thread', channelId: channel.channelId, threadId: thread.threadId }) }))
    ]);
    const chatItems = allChatItems.filter(item => item.conversation.kind === 'channel' || !(state.collapsedChannels ?? []).includes(item.conversation.channelId));
    collections = { sessions, channels, machines };
    const visibleItems = tab === 'channels' ? chatItems : collections[tab];
    let rows = visibleItems.map(x => row(x, tab));
    let selection = state.selection;
    if (!rows.some(x => x.id === selection)) selection = rows[0]?.id ?? null;
    let turns = [], messages = [], progress = { goal: null, todos: [] };
    let config = null, attachments = [], members = [], bindings = [], chatRecipients = [], chatSuperAgent = null, viewError = null;
    const conversation = tab === 'channels' ? visibleItems.find(item => conversationKey(item.conversation) === selection)?.conversation ?? null : null;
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
    } else if (selection && tab === 'channels') {
      const prefix = conversationPath(conversation);
      const response = await request(`${prefix}/messages`);
      messages = (Array.isArray(response?.messages) ? response.messages : []).map(message => {
        if (conversationKey(message.conversation) !== selection) throw new Error('Message returned for another chat conversation');
        return { ...message, attachments: [] };
      });
      messages = [...new Map(messages.map(message => [message.id, message])).values()];
      try {
        members = normalizeChannelMembersList(((await request(`${prefix}/members`))?.members ?? []).map(memberView));
        chatRecipients = conversation.kind === 'thread'
          ? normalizeChannelMembersList(((await request(`/api/v1/channels/${enc(conversation.channelId)}/members`))?.members ?? []).map(memberView))
          : members;
      } catch (error) { viewError = error.message || String(error); }
      const superagent = await request(`${prefix}/superagent`);
      chatSuperAgent = typeof superagent?.mode === "string" ? superagent : null;
      try { bindings = (await request(`${prefix}/bindings`))?.bindings ?? []; }
      catch (error) { viewError ??= error.message || String(error); }
      rows = visibleItems.map(item => row(item, tab, conversationKey(item.conversation) === selection ? members : null));
    } else if (selection && tab === 'machines') {
      [machineUsage, machineSessions] = await Promise.all([
        request(`/api/v1/machines/${enc(selection)}/usage`).catch(() => null),
        request(`/api/v1/machines/${enc(selection)}/sessions`).catch(() => null)
      ]);
    }
    if (current !== generation) return;
    const selected = visibleItems.find(x => row(x, tab).id === selection);
    const bound = new Set(members.map(member => member.sessionId).filter(Boolean));
    const channelKanbanCards = selection && tab === 'channels'
      ? ((await request(`/api/v1/channels/${enc(conversation.channelId)}/kanban`).catch(() => null))?.cards ?? [])
      : [];
    const candidates = tab === 'channels' ? sessions.filter(item => !bound.has(item.sessionId)) : [];
    const availableChannelSessions = sessions.map(item => ({
      sessionId: item.sessionId,
      title: item.title || item.sessionId,
      agentType: item.agentType || 'agent',
      machineId: item.machineId || 'local',
      status: item.status || 'idle',
      identity: seededIdentity(item.sessionId)
    }));
    if (viewError) state.error = viewError;
    else if (tab === 'channels') state.error = state.chatErrorsByConversation?.[selection] ?? null;
    Object.assign(state, { rows, selection, conversation, chatSuperAgent, channelSuperAgentInFlight: Boolean(state.superAgentInFlightByConversation?.[selection]), chatThread: conversation?.kind === 'thread' ? selected : null, chatRecipients, title: selected?.title || selected?.name || 'Pharos', turns, messages,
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
      members: tab === 'channels' ? members : [],
      ...(tab === 'channels' ? { canSend: Boolean(conversation) && selected?.status !== 'archived' } : {}),
      channelBindings: tab === 'channels' ? bindings : [],
      channelKanbanCards,
      channelJoinPrompt: tab === 'channels' && state.selection === previousSelection ? (state.channelJoinPrompt ?? null) : null,
      channelBindingCandidates: candidates,
      availableChannelSessions,
      canBindChannelSession: tab === 'channels',
      projectInventoryLoaded: true,
      machineUsage: tab === 'machines' ? machineUsage : null,
      machineInventoryStale: tab === 'machines' && Boolean(machineSessions?.inventoryStale),
      machineStaleProviders: tab === 'machines' && Array.isArray(machineSessions?.staleProviders) ? machineSessions.staleProviders : [],
      machineResumeHint: tab === 'machines' ? (state.selection === selection ? state.machineResumeHint ?? null : null) : null,
      projectSessions: tab === 'machines' && selection
        ? (Array.isArray(machineSessions?.sessions) ? machineSessions.sessions : sessions.filter(s => (s.machineId || 'local') === selection))
        : [] });
    if (conversation) {
      state.chatMessagesByConversation = { ...state.chatMessagesByConversation, [selection]: messages };
      if (messages.length && document.visibilityState !== 'hidden') {
        await request(`${conversationPath(conversation)}/members/human/ack`, { upToMessageId: messages.at(-1).id }, 'POST');
        if (current !== generation) return;
        state.rows = state.rows.map(row => row.id === selection ? { ...row, unreadCount: 0 } : row);
      }
    }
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
  async function sendMessage(payload) {
    if (!['sessions', 'channels'].includes(payload.tab)) throw new Error('Choose a Session or an explicit Channel/Thread conversation');
    if (payload.tab === 'sessions' && payload.conversation) throw new Error('A Session send cannot include a chat destination');
    if (payload.tab === 'channels' && payload.steer) throw new Error('Steering is available only for Sessions');
    if (payload.tab === 'sessions' && !payload.steer && String(payload.text ?? '').trimStart().startsWith('/')) unavailable('Session commands');
    const files = Array.isArray(payload.files) ? payload.files : [];
    const body = { text: payload.text };
    const conversation = payload.tab === 'channels' ? capturedConversation(payload) : null;
    const submissionId = conversation ? conversationKey(conversation) : payload.id;
    const requestID = payload.requestID;
    if (conversation) {
      if (payload.targetMemberIds !== undefined && (!Array.isArray(payload.targetMemberIds) || payload.targetMemberIds.some(id => typeof id !== 'string' || !id.trim()))) throw new Error('Select explicit Agent recipients');
      body.targetMemberIds = [...new Set(payload.targetMemberIds ?? [])];
    }
    if (payload.requestID && !payload.steer) {
      if (payload.tab === 'sessions') body.requestId = payload.requestID;
      else if (payload.tab === 'channels') body.idempotencyKey = payload.requestID;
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
    if (conversation) {
      state.chatErrorsByConversation = { ...state.chatErrorsByConversation, [submissionId]: null };
      if (state.selection === submissionId && state.tab === 'channels') state.error = null;
    } else state.error = null;
    const endpoint = payload.steer ? 'steer' : 'messages';
    const prefix = conversation ? conversationPath(conversation) : `/api/v1/sessions/${enc(payload.id)}`;
    const message = await request(`${prefix}/${endpoint}`, body);
    if (conversation && conversationKey(message.conversation) !== conversationKey(conversation)) throw new Error('Reply receipt returned for another chat conversation');
    state.submissionResults = { ...state.submissionResults, [submissionId]: { requestID, accepted: true,
      ...(conversation ? { conversation, messageId: message.id, receipt: message.receipt } : {}) } };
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
    const question = [...(state.serverQuestions ?? []), ...(state.pendingQuestions ?? [])].find(item => item.requestId === payload.requestId);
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
      const path = question.scope?.kind === 'server' ? `/api/v1/server-questions/${enc(question.requestId)}/resolve` : `/api/v1/sessions/${enc(question.sessionId)}/questions/${enc(question.requestId)}/resolve`;
      await request(path, body);
      markQuestionSettled(question.requestId);
      await loadAnsweredQuestions();
      syncQuestion();
      publish();
      await refresh();
    } catch (error) {
      // 409 alreadyResolved means another tab answered first: the card is done.
      if (error?.status === 409 && error?.code === 'alreadyResolved') {
        markQuestionSettled(question.requestId);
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
    const question = [...(state.serverQuestions ?? []), ...(state.pendingQuestions ?? [])].find(item => item.requestId === payload.requestId);
    if (!question || question.answerable !== false) return;
    const path = question.scope?.kind === 'server' ? `/api/v1/server-questions/${enc(question.requestId)}/dismiss` : `/api/v1/sessions/${enc(question.sessionId)}/questions/${enc(question.requestId)}/dismiss`;
    await request(path, {}, 'POST');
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
  async function bindChannelSession(payload) {
    const nickname = String(payload.nickname ?? '').trim();
    const sessionId = typeof payload.sessionId === 'string' ? payload.sessionId : '';
    if (!sessionId || !nickname) throw new Error('Choose a Session and a member name before binding');
    state.error = null;
    state.channelBindingInFlight = true;
    publish();
    try {
      await request(`${conversationPath(capturedConversation(payload))}/bindings/${enc(nickname)}`, { sessionId }, 'PUT');
    } finally {
      state.channelBindingInFlight = false;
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
        if (!['acp', 'opencode'].includes(instance.provider)) continue;
        const label = instance.provider === 'opencode' ? 'OpenCode' : 'ACP';
        agents.push({ provider: `${instance.provider}:${instance.id}`, displayName: `${label} · ${instance.id}`, installed: true, loggedIn: null });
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
    const configuredProvider = /^(acp|opencode):(.+)$/.exec(provider);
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
        provider: configuredProvider ? configuredProvider[1] : provider,
        ...(configuredProvider ? { providerInstanceId: configuredProvider[2] } : {}),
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
  async function openNewChannelModal() {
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
    state.newChannelModal = {
      open: true,
      title: '',
      idempotencyKey: nextIdempotencyKey('channel'),
      selectedSessionIds: [],
      availableSessions,
      submitting: false,
      error: null
    };
    publish();
  }
  function deriveChannelMemberBindings(selectedSessionIds, availableSessions) {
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
  async function createNewChannel(payload = {}) {
    const modal = state.newChannelModal;
    const availableSessions = modal?.availableSessions ?? state.availableChannelSessions ?? collections.sessions ?? [];
    const selectedSessionIds = Array.isArray(payload.sessionIds)
      ? payload.sessionIds
      : (modal?.selectedSessionIds ?? []);
    const bindings = deriveChannelMemberBindings(selectedSessionIds, availableSessions);
    const memberIds = normalizeChannelMemberIds(bindings.map(item => item.member));
    const rawTitle = String(payload.title ?? modal?.title ?? '').trim();
    const title = rawTitle || (bindings.length ? bindings.map(binding => binding.member).join(', ') : 'New Channel');
    const idempotencyKey = modal?.idempotencyKey || payload.idempotencyKey || nextIdempotencyKey('channel');
    if (state.newChannelModal) {
      state.newChannelModal = { ...state.newChannelModal, submitting: true, error: null };
      publish();
    }
    try {
      const created = await request('/api/v1/channels', { title, memberIds, projectIds: [], idempotencyKey }, 'POST');
      const targetChannelId = created?.channelId;
      if (!targetChannelId) throw new Error('Channel creation did not return an immutable ID');
      for (const binding of bindings) {
        await request(`/api/v1/channels/${enc(targetChannelId)}/bindings/${enc(binding.member)}`, { sessionId: binding.sessionId }, 'PUT');
      }
      state.newChannelModal = null;
      state.tab = 'channels';
      state.selection = conversationKey({ kind: 'channel', channelId: targetChannelId });
      await refresh();
    } catch (error) {
      if (state.newChannelModal) {
        state.newChannelModal = { ...state.newChannelModal, submitting: false, error: error.message || String(error) };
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
  async function handleKanbanAndChannelAction(action, payload = {}) {
    const conversation = capturedConversation(payload);
    const prefix = conversationPath(conversation);
    const parent = `/api/v1/channels/${enc(conversation.channelId)}`;
    if (action === 'createKanbanCard') {
      const title = String(payload.title ?? '').trim();
      if (!title) return;
      await request(`${parent}/kanban`, {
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
      await request(`${parent}/kanban/${enc(payload.cardId)}`, body, 'PATCH');
      await refresh();
    } else if (action === 'deleteKanbanCard') {
      if (!payload.cardId) return;
      await request(`${parent}/kanban/${enc(payload.cardId)}`, undefined, 'DELETE');
      await refresh();
    } else if (action === 'dispatchSuperAgent') {
      const objective = String(payload.objective ?? '').trim();
      if (!objective) return;
      if (payload.maxRounds !== undefined) throw new Error('SuperAgent uses an automatic-delivery limit, not execution rounds');
      const limit = Math.min(6, Math.max(1, Number(payload.maxAutomaticDeliveries) || 6));
      const tasks = Array.isArray(payload.tasks) ? [...payload.tasks] : [];
      const key = conversationKey(conversation);
      const fingerprint = JSON.stringify([objective, limit, tasks]);
      const previous = superAgentRequests.get(key);
      const idempotencyKey = payload.idempotencyKey || (previous?.fingerprint === fingerprint ? previous.key : nextIdempotencyKey('objective'));
      superAgentRequests.set(key, { key: idempotencyKey, fingerprint });
      state.superAgentInFlightByConversation = { ...state.superAgentInFlightByConversation, [key]: true };
      if (state.selection === key) state.channelSuperAgentInFlight = true;
      publish();
      try {
        const dispatched = await request(`${prefix}/superagent/dispatch`, {
          objective, maxAutomaticDeliveries: limit, idempotencyKey,
          ...(tasks.length ? { tasks } : {})
        }, 'POST');
        state.superAgentSubmissionResults = { ...state.superAgentSubmissionResults, [key]: { requestID: idempotencyKey, accepted: true, conversation, messageId: dispatched.messageId, receipt: dispatched.message?.receipt } };
        await refresh();
      } catch (error) {
        state.superAgentSubmissionResults = { ...state.superAgentSubmissionResults, [key]: { requestID: idempotencyKey, accepted: false, conversation } };
        throw error;
      } finally {
        state.superAgentInFlightByConversation = { ...state.superAgentInFlightByConversation, [key]: false };
        state.channelSuperAgentInFlight = Boolean(state.superAgentInFlightByConversation[state.selection]);
        publish();
      }
    } else if (action === 'copyChannelJoinPrompt') {
      const origin = typeof location !== 'undefined' && location.origin && location.origin !== 'null'
        ? location.origin
        : 'http://127.0.0.1:18790';
      const memberId = String(payload.memberId ?? '').trim() || 'external-agent';
      const serverPrompt = await request(`${prefix}/join-prompt?memberId=${enc(memberId)}&baseUrl=${enc(origin)}`);
      if (!serverPrompt?.prompt) throw new Error('Join instructions are unavailable');
      const prompt = serverPrompt.prompt;
      if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(prompt).catch(() => {});
      }
      if (state.selection === conversationKey(conversation)) state.channelJoinPrompt = prompt;
      publish();
    } else if (action === 'reconcileChannelDelivery') {
      if (!payload.messageId || !payload.memberId || !payload.state) return;
      await request(
        `${prefix}/deliveries/${enc(payload.messageId)}/${enc(payload.memberId)}/reconcile`,
        { state: payload.state, ...(payload.error ? { error: payload.error } : {}) },
        'POST'
      );
      await refresh();
    } else if (action === 'setChannelSuperAgent') {
      await request(`${prefix}/superagent`, {
        mode: payload.mode || 'none',
        ...(payload.memberId ? { memberId: payload.memberId } : {}),
      }, 'PUT');
      await refresh();
    } else if (action === 'bindChannelGitHubRepo') {
      if (!payload.repoId || !payload.fullName) return;
      await request(`${parent}/github-repos`, {
        githubHost: payload.githubHost || 'github.com',
        repoId: String(payload.repoId),
        fullName: String(payload.fullName),
        ...(Array.isArray(payload.allowedEvents) ? { allowedEvents: payload.allowedEvents } : {}),
      }, 'POST');
      await refresh();
    } else if (action === 'unbindChannelGitHubRepo') {
      if (!payload.repoId) return;
      const host = payload.githubHost || 'github.com';
      await request(`${parent}/github-repos/${enc(host)}/${enc(payload.repoId)}`, undefined, 'DELETE');
      await refresh();
    }
  }
  async function changeChildThread(action, payload) {
    const conversation = capturedConversation(payload);
    if (conversation.kind !== 'thread') throw new Error('Select a child Thread first');
    const body = action === 'assignThread' ? { defaultAssigneeMemberId: payload.memberId || null }
      : { status: action === 'archiveThread' ? 'archived' : 'open' };
    await request(conversationPath(conversation), body, 'PATCH');
    await refresh();
  }
  async function openNewThreadModal(payload) {
    const conversation = capturedConversation(payload);
    state.newChannelModal = { open: true, kind: 'thread', conversation: { kind: 'channel', channelId: conversation.channelId }, title: '', idempotencyKey: nextIdempotencyKey('thread'), selectedSessionIds: [], availableSessions: [] };
    publish();
  }
  async function createChildThread(payload) {
    const modal = state.newChannelModal;
    if (modal?.kind !== 'thread') throw new Error('Open a child Thread form first');
    const conversation = conversationRef(modal.conversation);
    const title = String(payload.title ?? modal.title ?? '').trim();
    if (!title) throw new Error('Enter a Thread title');
    state.newChannelModal = { ...modal, submitting: true, error: null }; publish();
    try {
      const child = await request(`${conversationPath(conversation)}/threads`, { title, idempotencyKey: modal.idempotencyKey }, 'POST');
      state.newChannelModal = null;
      state.tab = 'channels';
      state.selection = conversationKey({ kind: 'thread', channelId: conversation.channelId, threadId: child.threadId });
      await refresh();
    } catch (error) {
      if (state.newChannelModal?.idempotencyKey === modal.idempotencyKey) state.newChannelModal = { ...state.newChannelModal, submitting: false, error: error.message || String(error) };
      publish();
    }
  }
  async function dispatch(action, payload = {}) {
    if (bridge) { bridge.postMessage({ action, payload }); return; }
    let operationConversation = null;
    try {
      if (payload.conversation) operationConversation = capturedConversation(payload);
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
      else if (action === 'toggleChannel') {
        const parent = conversationRef(payload.conversation);
        if (parent.kind !== 'channel') throw new Error('Only a Channel can expand child Threads');
        const collapsed = new Set(state.collapsedChannels ?? []);
        if (collapsed.has(parent.channelId)) collapsed.delete(parent.channelId);
        else {
          collapsed.add(parent.channelId);
          if (state.conversation?.kind === 'thread' && state.conversation.channelId === parent.channelId) state.selection = conversationKey(parent);
        }
        state.collapsedChannels = [...collapsed]; await refresh();
      }
      else if (['assignThread','archiveThread','reopenThread'].includes(action)) await changeChildThread(action, payload);
      else if (action === 'openNewThreadModal') await openNewThreadModal(payload);
      else if (action === 'openNewChannelModal') await openNewChannelModal();
      else if (action === 'closeNewChannelModal') { state.newChannelModal = null; publish(); }
      else if (action === 'toggleNewChannelSession') {
        if (state.newChannelModal && payload.sessionId) {
          const current = new Set(state.newChannelModal.selectedSessionIds ?? []);
          if (current.has(payload.sessionId)) current.delete(payload.sessionId);
          else current.add(payload.sessionId);
          state.newChannelModal = {
            ...state.newChannelModal,
            title: payload.title !== undefined ? String(payload.title) : state.newChannelModal.title,
            selectedSessionIds: [...current],
            error: null
          };
          publish();
        }
      }
      else if (action === 'createNewChannel') { if (state.newChannelModal?.kind === 'thread') await createChildThread(payload); else await createNewChannel(payload); }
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
      else if (action === 'openQuestionExternal') {
        const question = [...(state.serverQuestions ?? []), ...(state.pendingQuestions ?? [])].find(item => item.requestId === payload.requestId);
        if (!question) throw new Error('Question is no longer active');
        const popup = window.open('about:blank', '_blank');
        try {
          const path = question.scope?.kind === 'server' ? `/api/v1/server-questions/${enc(question.requestId)}/external/${enc(payload.fieldId)}` : `/api/v1/sessions/${enc(question.sessionId)}/questions/${enc(question.requestId)}/external/${enc(payload.fieldId)}`;
          const response = await request(path);
          const target = new URL(response.url);
          if (!['http:', 'https:'].includes(target.protocol)) throw new Error('Invalid external URL');
          if (!popup) throw new Error('The browser blocked the external window');
          popup.opener = null;
          popup.location.href = target.href;
        } catch (error) { popup?.close(); throw error; }
      }
      else if (action === 'dismissStaleQuestion') await dismissStaleQuestion(payload);
      else if (action === 'sessionConfig' || action === 'model' || action === 'mode') await updateConfiguration(action, payload);
      else if (action === 'bindChannelSession') await bindChannelSession(payload);
      else if (action === 'avatar' || action === 'resetAvatar') await updateIdentity(action, payload);
      else if (action === 'stop' || action === 'revive') await lifecycle(action, payload);
      else if (action === 'enqueueSessionPrompt' || action === 'updateSessionQueueItem' || action === 'deleteSessionQueueItem' || action === 'drainSessionQueue' || action === 'reconcileSessionQueueItem') await handleQueueAction(action, payload);
      else if (action === 'commitSessionGit' || action === 'pushSessionGit' || action === 'createSessionPr' || action === 'deleteSessionWorktree') await handleGitAction(action, payload);
      else if (action === 'refreshMachineUsage') await refreshMachineUsage(payload);
      else if (action === 'createKanbanCard' || action === 'updateKanbanCard' || action === 'deleteKanbanCard' || action === 'dispatchSuperAgent' || action === 'copyChannelJoinPrompt' || action === 'reconcileChannelDelivery' || action === 'setChannelSuperAgent' || action === 'bindChannelGitHubRepo' || action === 'unbindChannelGitHubRepo') await handleKanbanAndChannelAction(action, payload);
      else unavailable(action);
    } catch (error) {
      if (action === 'send' || action === 'enqueueSessionPrompt') {
        const id = operationConversation ? conversationKey(operationConversation) : payload.id;
        state.submissionResults = { ...state.submissionResults, [id]: { requestID: payload.requestID, accepted: false, ...(operationConversation ? { conversation: operationConversation } : {}) } };
      }
      if (action === 'sessionConfig' || action === 'model' || action === 'mode') state.configurationInFlight = false;
      if (action === 'bindChannelSession') state.channelBindingInFlight = false;
      const detail = error.message || String(error);
      if (operationConversation) {
        const key = conversationKey(operationConversation);
        state.chatErrorsByConversation = { ...state.chatErrorsByConversation, [key]: detail };
        if (state.tab === 'channels' && state.selection === key) state.error = detail;
      } else state.error = detail;
      publish();
    }
  }
  async function refreshLive() {
    try {
      await loadInteractions();
      await loadQuestions();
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
        if (event.eventType === 'chatMessageReceived' && event.chatMessage) {
          const incoming = event.chatMessage;
          const key = conversationKey(incoming.conversation);
          const cached = state.chatMessagesByConversation?.[key] ?? [];
          const existed = cached.some(message => message.id === incoming.id);
          const messages = [...new Map([...cached, { ...incoming, attachments: [] }].map(message => [message.id, message])).values()];
          state.chatMessagesByConversation = { ...state.chatMessagesByConversation, [key]: messages };
          if (state.tab === 'channels' && state.selection === key) state.messages = messages;
          else if (!existed) state.rows = state.rows.map(row => row.id === key ? { ...row, unreadCount: (row.unreadCount || 0) + 1 } : row);
          publish();
        } else if (event.eventType === 'chatReceiptUpdated') {
          const key = conversationKey(event.conversation);
          const messages = (state.chatMessagesByConversation?.[key] ?? []).map(message => message.id === event.messageId ? { ...message, receipt: event.receipt } : message);
          state.chatMessagesByConversation = { ...state.chatMessagesByConversation, [key]: messages };
          if (state.tab === 'channels' && state.selection === key) state.messages = messages;
          const result = state.submissionResults[key];
          if (result?.messageId === event.messageId) state.submissionResults = { ...state.submissionResults, [key]: { ...result, receipt: event.receipt } };
          publish();
        } else if ((event.eventType === 'approvalRequired' || event.eventType === 'approvalUpdated') && event.approval) {
          upsertApproval(event.approval);
          syncApproval();
          publish();
        } else if (event.eventType === 'approvalWithdrawn' || event.eventType === 'approvalResolved' || event.eventType === 'approval.expired') {
          removeApproval(event.approvalId);
          syncApproval();
          publish();
          if (event.eventType === 'approvalResolved') loadAnswered().catch(() => {}).then(publish);
        } else if (event.eventType === 'question.requested' && event.request) {
          questionRevision++;
          upsertQuestion(event.request);
          syncQuestion();
          publish();
        } else if (event.eventType === 'question.resolved' || event.eventType === 'question.expired') {
          questionRevision++;
          markQuestionSettled(event.requestId);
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
    state = { tab: 'sessions', selection: null, title: 'Pharos', theme: matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light', rows: [], identity: { ...identity }, activity: 'idle', canSend: true, detail: null, turns: [], streamingText: '', reasoningText: '', tools: [], approval: null, pendingApprovals: [], answeredApprovals: [], question: null, pendingQuestions: [], serverQuestions: [], answeredQuestions: [], hitlCapabilities: [], goal: null, todos: [], messages: [], members: [], sessionConfiguration: [], capabilities: {}, supportsTextAttachments: false, configurationInFlight: false, attachments: [], sessionQueue: null, sessionGitStatus: null, sessionGitResult: null, channelBindings: [], channelKanbanCards: [], channelJoinPrompt: null, channelSuperAgentInFlight: false, channelBindingCandidates: [], availableChannelSessions: [], canBindChannelSession: false, channelBindingInFlight: false, sessionArchiveFilter: 'active', collapsedChannels: [], machineSessionFilter: 'all', machineUsage: null, machineUsageRefreshing: false, machineInventoryStale: false, machineStaleProviders: [], machineResumeHint: null, archivedToast: null, lifecycleConfirmModal: null, newSessionModal: null, newChannelModal: null, error: null, submissionResults: {} };
    publish();
    loadApprovals().catch(error => { state.error = error.message || String(error); publish(); });
    loadQuestions().catch(error => { state.error = error.message || String(error); publish(); });
    loadIdentity().catch(error => { state.error = error.message || String(error); publish(); });
    refresh().catch(error => { state.error = error.message; publish(); });
    connect();
  }
  window.pharosTransport = Object.freeze({ dispatch, start, conversationKey, conversationPath });
})();
