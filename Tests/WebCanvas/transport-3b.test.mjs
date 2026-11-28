import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'

// Phase 3b data layer gates (REPORT §16.6): the pure Host-transport mappers are
// plain ES modules so they run under Node exactly as they run in the browser.
// Fixtures are real captured sessions inverse-mapped through the Rust
// `pharos-adapter-dsh` expected-parts contract; nothing here is invented.
import {
  EventLog,
  controlBaseline,
  epochMs,
  followSnapshot,
  permissionPreset,
  projectionValues,
  sessionListValue,
  workspaceBaseline,
} from '../../webui-build/src/pharos-host/map-session.js'
import { GENERIC_TOOL_VIEW, normalizeToolInput, toolViewKey } from '../../webui-build/src/pharos-host/map-tools.js'
import {
  approvalCallId,
  approvalReason,
  approvalRequest,
  dshApprovalDecision,
  pharosApprovalDecision,
  pharosQuestionResolution,
  questionItems,
  questionRequest,
} from '../../webui-build/src/pharos-host/map-hitl.js'
import { livePharosApi, replayPharosApi } from '../../webui-build/src/pharos-host/pharos-api.js'
import { createHostGateway } from '../../webui-build/src/pharos-host/dsh-gateway.js'

const root = new URL('../../', import.meta.url)
const fixture = async (name) =>
  JSON.parse(await readFile(new URL(`webui-build/src/pharos-host/fixtures/${name}.json`, root), 'utf8'))
const chrome = JSON.parse(await readFile(new URL('webui-build/src/pharos-host/host-chrome.json', root), 'utf8'))

const rich = await fixture('dsh-rich')
const richId = rich.sessions[0].sessionId
const richTurns = rich.history[richId]
const second = await fixture('dsh-second')
const empty = { sessions: [], history: {}, progress: {}, config: {}, interactions: {}, events: [] }
const hitl = await fixture('dsh-approval')
const questionFx = await fixture('dsh-question')
const streamingFx = await fixture('dsh-streaming')
const codex = await fixture('codex-real')
const cursor = await fixture('cursor-real')

/** Surface event types require `surfaceOp: 'append'` on the dsh wire. */
const SURFACE = new Set(['system/message', 'developer/message', 'user/message', 'assistant/message', 'tool/result'])

test('stock DSH prompt requests preserve session, request identity and delivery mode', async () => {
  const calls = []
  const api = livePharosApi({ fetch: async (url, init) => {
    calls.push({ url, body: JSON.parse(init.body) })
    return { ok: true, text: async () => '{}' }
  } })
  const gateway = createHostGateway({ api, chrome })
  for (const mode of ['queue', 'steer']) {
    await gateway.handleUnaryForTest('session/prompt', { request: {
      sessionId: 'claude-1', requestId: `native-${mode}`, mode,
      content: [{ type: 'text', text: 'hello' }]
    } })
    assert.equal(calls.at(-1).url, `/api/v1/sessions/claude-1/${mode === 'steer' ? 'steer' : 'messages'}`)
    assert.deepEqual(calls.at(-1).body, { text: 'hello', requestId: `native-${mode}` })
  }
  await assert.rejects(gateway.handleUnaryForTest('session/prompt', { request: {
    sessionId: 'claude-1', mode: 'queue', content: [{ type: 'file', receiptId: 'opaque' }]
  } }), /content/i)
  assert.equal(calls.length, 2, 'unsupported content must not be silently dropped')
});

function followFor(fixtureSet) {
  const session = fixtureSet.sessions[0]
  return followSnapshot({
    session,
    turns: fixtureSet.history[session.sessionId],
    progress: fixtureSet.progress[session.sessionId],
    config: fixtureSet.config[session.sessionId],
  })
}

test('a thin adapter reply remains visible when canonical parts contain only the user prompt', () => {
  for (const withTextPart of [false, true]) {
    const turn = {
      ...richTurns[0], assistantText: ['SAVED_REPLY'],
      parts: [{ type: 'userText', text: 'Saved prompt' }, ...(withTextPart ? [{ type: 'text', text: 'SAVED_REPLY' }] : [])]
    }
    const snapshot = followSnapshot({ session: { ...rich.sessions[0], agentType: 'claude' }, turns: [turn], progress: {}, config: {} })
    const events = snapshot.records.map(record => record.event)
    assert.equal(events.filter(event => event.type === 'user/message').length, 1)
    const texts = events.filter(event => event.type === 'assistant/message').flatMap(event => event.data.message.content).filter(part => part.type === 'text').map(part => part.text)
    assert.deepEqual(texts, ['SAVED_REPLY'], 'use the real fallback text once, without duplicating existing text parts')
  }
})

test('captured replay fixtures are real provider data, not synthetic', () => {
  assert.ok(rich.provenance.source.endsWith('wire-rich.json'))
  assert.equal(rich.sessions[0].agentType, 'dsh')
  const partTypes = new Set(richTurns.flatMap((turn) => turn.parts.map((part) => part.type)))
  for (const expected of ['userText', 'step', 'text', 'reasoning', 'toolCall', 'usage']) {
    assert.ok(partTypes.has(expected), `rich fixture carries a real ${expected} part`)
  }
  assert.ok(richTurns.flatMap((turn) => turn.parts).some((part) => part.type === 'toolCall' && part.name === 'bash'))
})

test('dump: every captured tool name has a real dsh toolview key or the documented fallback', () => {
  const names = new Set(richTurns.flatMap((turn) => turn.parts.filter((part) => part.type === 'toolCall').map((part) => part.name)))
  for (const name of names) assert.notEqual(toolViewKey(name), '', `view key for ${name}`)
  assert.equal(toolViewKey('bash'), 'bash')
  assert.equal(toolViewKey('read'), 'read')
  assert.equal(toolViewKey('edit'), 'edit')
  assert.equal(toolViewKey('write'), 'write')
  assert.equal(toolViewKey('grep'), 'grep')
  assert.equal(toolViewKey('glob'), 'glob')
  assert.equal(toolViewKey('todo_write'), 'todo_write')
  assert.equal(toolViewKey('ask_user_question'), 'ask_user_question')
})

test('unknown and MCP tools fall through to the generic view exactly like dsh', () => {
  assert.equal(toolViewKey('mcp__filesystem__read_file'), GENERIC_TOOL_VIEW)
  assert.equal(toolViewKey('mcp__server__tool'), GENERIC_TOOL_VIEW)
  assert.equal(toolViewKey('some_future_tool'), GENERIC_TOOL_VIEW)
  assert.equal(toolViewKey(''), GENERIC_TOOL_VIEW)
  assert.equal(toolViewKey('commandExecution'), 'bash')
  assert.equal(toolViewKey('fileChange'), 'apply_patch')
  assert.equal(toolViewKey('execute'), 'bash')
})

test('vendor tool arguments are normalized only when the dsh card can read them faithfully', () => {
  assert.equal(normalizeToolInput('bash', '{"command":"echo hi"}'), '{"command":"echo hi","description":"echo hi"}')
  assert.equal(
    normalizeToolInput('bash', '{"command":"pwd","description":"Show cwd"}'),
    '{"command":"pwd","description":"Show cwd"}',
  )
  // Unknown/card-incompatible shapes are passed through untouched (generic card).
  assert.equal(normalizeToolInput('edit', '{"file_path":"a"}'), '{"file_path":"a"}')
  assert.equal(normalizeToolInput('bash', 'not json'), 'not json')
})

test('a captured session becomes a contiguous dsh durable event log from seq 0', () => {
  const snapshot = followFor(rich)
  assert.equal(snapshot.type, 'snapshot')
  assert.equal(snapshot.header.version, 4)
  assert.equal(snapshot.header.id, richId)
  assert.equal(snapshot.hasMore, false)
  assert.equal(snapshot.assistantStream.revision, 0)
  assert.ok(snapshot.records.length > 100)
  let expected = 0
  for (const record of snapshot.records) {
    assert.equal(record.type, 'event')
    assert.equal(record.event.seq, expected, 'durable seq stays contiguous')
    expected += 1
    assert.equal(typeof record.event.type, 'string')
    assert.ok(Number.isSafeInteger(record.event.time))
    assert.ok(record.event.data !== undefined)
    const surface = SURFACE.has(record.event.type)
    if (surface) assert.equal(record.event.surfaceOp, 'append', `${record.event.type} carries its surface op`)
    else assert.equal(record.event.surfaceOp, undefined, `${record.event.type} is not a surface event`)
  }
  assert.equal(snapshot.cursor, expected - 1)
  assert.equal(snapshot.projections.asOfSeq, snapshot.cursor)
})

test('captured transcript order is user prompt, steps, reasoning, text and per-tool calls/results', () => {
  const snapshot = followFor(rich)
  const events = snapshot.records.map((record) => record.event)
  const turn1 = events.filter((event) => event.data?.turn === 1 || event.type === 'turn/start')
  assert.equal(turn1[0].type, 'turn/start')
  const userMessage = events.find((event) => event.type === 'user/message')
  assert.equal(userMessage.data.source.kind, 'user')
  assert.match(userMessage.data.content[0].text, /Create hello\.txt/)
  const assistant = events.find((event) => event.type === 'assistant/message')
  const kinds = assistant.data.message.content.map((block) => block.type)
  assert.ok(kinds.includes('text'))
  assert.ok(kinds.includes('reasoning') || kinds.includes('tool-call'))
  assert.equal(assistant.data.message.source.kind, 'model')
  assert.equal(typeof assistant.data.message.source.provider, 'string')
  const call = events.find((event) => event.type === 'tool/call')
  assert.equal(typeof call.data.arguments, 'string')
  const result = events.find((event) => event.type === 'tool/result')
  assert.equal(result.data.message.role, 'tool')
  assert.equal(result.data.message.source.kind, 'tool')
})

test('bash/read/write/edit tool parts keep the exact captured args, output and opaque meta', () => {
  const parts = richTurns.flatMap((turn) => turn.parts).filter((part) => part.type === 'toolCall')
  const bash = parts.find((part) => part.name === 'bash')
  assert.match(bash.input, /pwd && ls -la/)
  assert.match(bash.output, /README\.md/)
  assert.equal(bash.exitCode, 0)
  assert.equal(typeof bash.meta.cwd, 'string')
  const read = parts.find((part) => part.name === 'read')
  assert.match(read.output, /^<path>.+<\/path>\n<type>file<\/type>/)
  assert.ok(Array.isArray(read.meta.lines))
  const edit = parts.find((part) => part.name === 'edit')
  assert.ok(Array.isArray(edit.meta.diffs))
  assert.equal(typeof edit.meta.diffs[0].oldText, 'string')
  assert.equal(typeof edit.meta.diffs[0].newText, 'string')
  const write = parts.find((part) => part.name === 'write' && Array.isArray(part.meta?.diffs))
  assert.equal(write.meta.operation, 'create')
})

test('writes a tool result only after its tool call, and stops as a Stopped turn', () => {
  const snapshot = followFor(rich)
  const events = snapshot.records.map((record) => record.event)
  const callSeq = new Map()
  for (const event of events) {
    if (event.type === 'tool/call') callSeq.set(event.data.callId, event.seq)
    if (event.type === 'tool/result') {
      const message = event.data.message
      assert.ok(callSeq.has(message.toolCallId), 'tool/result follows its tool/call')
      assert.ok(event.seq > callSeq.get(message.toolCallId))
    }
  }
  const aborted = events.filter((event) => event.type === 'turn/end' && event.data.reason.kind === 'aborted')
  assert.ok(aborted.length >= 1, 'real interrupted turns map to dsh aborted')
  const interruptedTool = partsOfType(events, 'tool/result').find(
    (event) => event.data.message.isError === true && event.data.error?.code === 'interrupted',
  )
  if (interruptedTool !== undefined) assert.equal(interruptedTool.data.error.name, 'interrupted')
})

function partsOfType(events, type) {
  return events.filter((event) => event.type === type)
}

test('an in-progress map keeps the turn open (dsh running presentation), no invented completion', () => {
  const snapshot = followFor(streamingFx)
  const events = snapshot.records.map((record) => record.event)
  const lastTurn = 7
  assert.ok(events.some((event) => event.type === 'turn/start' && event.data.turn === lastTurn))
  assert.equal(events.filter((event) => event.type === 'turn/end' && event.data.turn === lastTurn).length, 0)
  const sessions = sessionListValue(streamingFx.sessions)
  assert.equal(sessions.items[0].running, true)
})

test('stopped/interrupted turns are carried as aborted, never as a completed turn', () => {
  const events = followFor(rich).records.map((record) => record.event)
  const aborted = events.filter((event) => event.type === 'turn/end' && event.data.reason.kind === 'aborted')
  assert.ok(aborted.length >= 1, 'the captured session has real stopped turns')
  // A second real captured session still round-trips as a plain completed turn.
  const secondEvents = followFor(second).records.map((record) => record.event)
  const ends = secondEvents.filter((event) => event.type === 'turn/end')
  assert.equal(ends.length, 1)
  assert.equal(ends[0].data.reason.kind, 'completed')
  assert.equal(second.history[second.sessions[0].sessionId][0].status, 'completed')
})

test('turn statuses on the wire are the real Pharos snake_case vocabulary', () => {
  const known = new Set(['in_progress', 'completed', 'failed', 'cancelled', 'needs_human'])
  for (const fixtureSet of [rich, second, streamingFx]) {
    for (const turn of fixtureSet.history[fixtureSet.sessions[0].sessionId]) {
      assert.ok(known.has(turn.status), `unexpected turn status ${turn.status}`)
    }
  }
  const streamed = streamingFx.history[streamingFx.sessions[0].sessionId].at(-1)
  assert.equal(streamed.status, 'in_progress')
  const events = followFor(streamingFx).records.map((record) => record.event)
  assert.equal(events.some((event) => event.type === 'turn/end' && event.data.turn === streamed.turnNumber), false)
})

test('a truly empty session renders no invented transcript (empty-hero precondition)', () => {
  const session = { sessionId: 'empty-session', title: 'New Session', workspacePath: '/tmp/ws', status: 'idle', updatedAt: '2026-11-13T00:00:00Z' }
  const snapshot = followSnapshot({ session, turns: [], progress: { goal: null, todos: [] }, config: { mode: 'safe' } })
  const events = snapshot.records.map((record) => record.event)
  assert.equal(events.some((event) => event.type === 'user/message' || event.type === 'assistant/message' || event.type === 'tool/call'), false)
  assert.equal(snapshot.projections.values.sessionListMetadata.blank, true)
  assert.equal(snapshot.projections.values.sessionStats.turns, 0)
  assert.equal(sessionListValue(empty.sessions).items.length, 0)
  assert.equal(workspaceBaseline(empty.sessions).value.items.length, 0)
})

test('session list / workspace baseline use only real Pharos session fields', () => {
  const sessions = sessionListValue(rich.sessions)
  assert.equal(sessions.items.length, 1)
  assert.equal(sessions.items[0].sessionId, richId)
  assert.equal(sessions.items[0].cwd, rich.sessions[0].workspacePath)
  assert.equal(typeof sessions.items[0].updatedAt, 'number')
  const workspace = workspaceBaseline(rich.sessions)
  assert.equal(workspace.type, 'baseline')
  assert.equal(workspace.value.items.length, 1)
  assert.equal(workspace.value.items[0].path, rich.sessions[0].workspacePath)
  assert.deepEqual(workspace.value.items[0].sessionIds, [richId])
  assert.deepEqual(workspace.value.archivedSessionIds, [])
})

test('projections carry only values the parts can prove (no fabricated cost, model, timings)', () => {
  const session = rich.sessions[0]
  const values = projectionValues(session, richTurns, rich.progress[richId], rich.config[richId])
  const usageParts = richTurns.flatMap((turn) => turn.parts).filter((part) => part.type === 'usage')
  const expectedInput = usageParts.reduce((sum, part) => sum + (part.inputTokens ?? 0), 0)
  assert.equal(values.tokenUsage.uncachedInputTokens, expectedInput)
  assert.ok(values.sessionStats.turns === richTurns.length)
  assert.equal(values.permissions.currentValue, 'workspace-write')
  // dsh has no monetary cost anywhere; Pharos must never derive one from tokens.
  const serialized = JSON.stringify(values).toLowerCase()
  assert.equal(serialized.includes('cost'), false)
  assert.equal(serialized.includes('usd'), false)
  // No provider/model invented: it comes from a real usage part.
  assert.deepEqual(values.modelSelection.lastUsed, { provider: 'opencode-go', model: 'deepseek-v4.1-flash' })
  for (const part of usageParts) {
    assert.equal('costUsd' in part, false)
    assert.equal('usd' in part, false)
  }
})

test('permission preset mapping keeps Pharos Safe/YOLO on dsh native presets', () => {
  assert.equal(permissionPreset('safe'), 'workspace-write')
  assert.equal(permissionPreset('yolo'), 'danger-full-access')
  assert.equal(permissionPreset(undefined), 'workspace-write')
})

test('control baseline uses the dsh projection wire views for the real session', () => {
  const baseline = controlBaseline([
    {
      session: rich.sessions[0],
      turns: richTurns,
      progress: rich.progress[richId],
      config: rich.config[richId],
    },
  ])
  assert.equal(baseline.type, 'baseline')
  const projection = baseline.value.projections[richId]
  assert.ok(projection.asOfSeq > 0)
  assert.equal(projection.values.permissions.currentValue, 'workspace-write')
  assert.equal(projection.values.workingDirectory, rich.sessions[0].workspacePath)
  assert.ok(Array.isArray(projection.values.turnOutline))
  assert.equal(projection.values.turnOutline.length, richTurns.length)
})

test('approvals map a real captured approval record onto the dsh card contract', () => {
  const approval = hitl.interactions[richId].approvals[0]
  assert.ok(approval.approvalId.startsWith('pharos-'))
  assert.equal(approval.kind.type, 'toolPermission')
  const request = approvalRequest(approval)
  assert.equal(request.toolName, 'write')
  assert.equal(typeof request.callId, 'string')
  assert.match(request.reason, /escalate sandbox to danger-full-access/)
  assert.equal(approvalReason(approval), request.reason)
  assert.equal(approvalCallId(approval), request.callId)
  assert.equal(dshApprovalDecision('allowedOnce'), 'allowed-once')
  assert.equal(dshApprovalDecision('rejected'), 'rejected')
  assert.equal(pharosApprovalDecision('allowed-once'), 'allowedOnce')
  assert.equal(pharosApprovalDecision('rejected'), 'rejected')
})

test('questions map the real ask_user_question batch onto the dsh question card', () => {
  const question = questionFx.interactions[richId].questions[0]
  const request = questionRequest(question)
  assert.equal(request.questions.length, 1)
  assert.equal(request.questions[0].id, 'plan_target')
  assert.match(request.questions[0].question, /What should the plan cover/)
  assert.ok(request.questions[0].options.length >= 1)
  assert.equal(typeof request.wait.callId, 'string')
  const items = questionItems(question)
  assert.equal(items[0].options[0].label.length > 0, true)
  const resolution = pharosQuestionResolution(
    { answers: [{ id: 'plan_target', selected: ['Re-plan the earlier three steps (Recommended)'] }] },
    'answered',
  )
  assert.equal(resolution.outcome, 'answered')
  assert.equal(resolution.answers[0].questionId, 'plan_target')
  assert.deepEqual(resolution.answers[0].selected, ['Re-plan the earlier three steps (Recommended)'])
})

test('the gateway answers an approval through the real Pharos resolve route', async () => {
  const api = replayPharosApi(hitl)
  const gateway = createHostGateway({ api, chrome, home: '/home/box' })
  await gateway.handleUnaryForTest('session/list', {})
  assert.equal(gateway.state.sessions.length, 1)
  const approvalId = hitl.interactions[richId].approvals[0].approvalId
  gateway.state.hitlEventIds.set(approvalId, 'evt-allow')
  const outcome = await gateway.handleEventResultForTest({
    clientId: 'pharos-host',
    eventId: 'evt-allow',
    outcome: { kind: 'result', value: 'allowed-once' },
  })
  assert.equal(outcome.ok, true)
  const resolved = api.resolved.filter((entry) => entry.op === 'resolveApproval')
  assert.equal(resolved.length, 1)
  assert.equal(resolved[0].approvalId, approvalId)
  assert.equal(resolved[0].decision, 'allowedOnce')
  assert.equal(gateway.state.hitlEventIds.has(approvalId), false)
})

test('the gateway answers a question through the real Pharos resolve route', async () => {
  const api = replayPharosApi(questionFx)
  const gateway = createHostGateway({ api, chrome, home: '/home/box' })
  await gateway.handleUnaryForTest('session/list', {})
  const questionId = questionFx.interactions[richId].questions[0].requestId
  gateway.state.hitlEventIds.set(questionId, 'evt-q')
  await gateway.handleEventResultForTest({
    clientId: 'pharos-host',
    eventId: 'evt-q',
    outcome: { kind: 'result', value: { answers: [{ id: 'plan_target', selected: ['Re-plan the earlier three steps (Recommended)'] }] } },
  })
  const resolved = api.resolved.filter((entry) => entry.op === 'resolveQuestion')
  assert.equal(resolved.length, 1)
  assert.equal(resolved[0].requestId, questionId)
  assert.equal(resolved[0].outcome, 'answered')
  assert.equal(resolved[0].answers[0].questionId, 'plan_target')
})

test('the gateway exposes the real Pharos session list and unknown methods stay undefined (capability honest)', async () => {
  const api = replayPharosApi(rich)
  const gateway = createHostGateway({ api, chrome, home: '/home/box' })
  const list = await gateway.handleUnaryForTest('session/list', {})
  assert.equal(list.items[0].sessionId, richId)
  const catalog = await gateway.handleUnaryForTest('session/modelCatalog', {})
  // Only models proven by real usage parts are advertised.
  assert.equal(catalog.groups.length, 1)
  assert.equal(catalog.groups[0].id, 'opencode-go')
  assert.equal(catalog.default.model, 'deepseek-v4.1-flash')
  // Unknown unary methods answer the wire's undefined (NO_VALUE), never invented data.
  const unhandled = await gateway.handleUnaryForTest('commands/list', { agentId: richId })
  assert.equal(typeof unhandled, 'symbol', 'the wire NO_VALUE marker, never invented data')
})

test('ETag-free JSON helpers: a real timestamp parses and an absent one degrades to 0', () => {
  assert.equal(epochMs('2026-11-13T00:27:51.430Z'), Date.parse('2026-11-13T00:27:51.430Z'))
  assert.equal(epochMs(undefined), 0)
  assert.equal(epochMs('not-a-date'), 0)
})

test('EventLog allocates contiguous sequence numbers from the requested base', () => {
  const log = new EventLog(7)
  assert.equal(log.next(), 7)
  assert.equal(log.next(), 8)
  assert.equal(log.seq, 9)
})

test('the live data source uses only the real Pharos HTTP routes (no invented endpoints)', async () => {
  const calls = []
  const api = livePharosApi({
    fetch: async (url, init) => {
      calls.push({ url, method: init?.method ?? 'GET', body: init?.body })
      return new Response(JSON.stringify(url.endsWith('/approval') ? { ok: true } : url.endsWith('/events') ? [] : { ok: true }), {
        status: 200,
        headers: { 'content-type': 'application/json' },
      })
    },
    WebSocket: class {},
    base: '',
  })
  await api.listSessions()
  await api.history('s 1')
  await api.progress('s 1')
  await api.config('s 1')
  await api.interactions('s 1')
  await api.sendMessage('s 1', 'hello')
  await api.stopSession('s 1')
  await api.resolveApproval('s 1', 'a 1', 'allowedOnce')
  await api.resolveQuestion('s 1', 'q 1', { outcome: 'answered', answers: [] })
  const urls = calls.map((call) => call.url)
  assert.deepEqual(urls, [
    '/api/v1/sessions',
    '/api/v1/sessions/s%201/history',
    '/api/v1/sessions/s%201/progress',
    '/api/v1/sessions/s%201/config',
    '/api/v1/sessions/s%201/interactions',
    '/api/v1/sessions/s%201/messages',
    '/api/v1/sessions/s%201/stop',
    '/api/v1/sessions/s%201/approval',
    '/api/v1/sessions/s%201/questions/q%201/resolve',
  ])
  assert.deepEqual(calls[5].body, JSON.stringify({ text: 'hello' }))
  assert.deepEqual(calls[7].body, JSON.stringify({ approvalId: 'a 1', decision: 'allowedOnce' }))
})

test('a real Pharos error envelope becomes a typed error (no silent empty data)', async () => {
  const api = livePharosApi({
    fetch: async () => new Response(JSON.stringify({ error: { code: 'sessionNotFound', message: 'no such session' } }), {
      status: 404,
      headers: { 'content-type': 'application/json' },
    }),
    WebSocket: class {},
  })
  await assert.rejects(() => api.history('missing'), (error) => {
    assert.equal(error.code, 'sessionNotFound')
    assert.equal(error.message, 'no such session')
    return true
  })
})

test('codex and cursor real captures render as dsh turns with per-tool parts (all three providers)', () => {
  for (const [fixtureSet, agentType] of [[codex, 'codex'], [cursor, 'cursor']]) {
    assert.equal(fixtureSet.sessions[0].agentType, agentType)
    const sessionId = fixtureSet.sessions[0].sessionId
    const turns = fixtureSet.history[sessionId]
    assert.equal(turns.length, 1)
    const snapshot = followSnapshot({
      session: fixtureSet.sessions[0],
      turns,
      progress: fixtureSet.progress[sessionId],
      config: fixtureSet.config[sessionId],
    })
    const events = snapshot.records.map((record) => record.event)
    assert.ok(events.some((event) => event.type === 'user/message'))
    assert.ok(events.some((event) => event.type === 'assistant/message'))
    assert.ok(events.filter((event) => event.type === 'tool/call').length >= 2)
    assert.ok(events.filter((event) => event.type === 'tool/result').length >= 2)
    const names = turns[0].parts.filter((part) => part.type === 'toolCall').map((part) => part.name)
    assert.ok(names.includes('bash'))
    assert.equal(JSON.stringify(events).toLowerCase().includes('cost'), false)
  }
  // cursor exposes a real edit diff via opaque provider meta (dsh fs diff card)
  const cursorParts = cursor.history[cursor.sessions[0].sessionId][0].parts
  const edit = cursorParts.find((part) => part.type === 'toolCall' && part.name === 'edit')
  assert.ok(Array.isArray(edit.meta.diffs))
  assert.equal(typeof edit.meta.diffs[0].oldText, 'string')
  // codex commandExecution normalizes onto the dsh bash card vocabulary
  const codexEvents = followSnapshot({
    session: codex.sessions[0],
    turns: codex.history[codex.sessions[0].sessionId],
    progress: null,
    config: codex.config[codex.sessions[0].sessionId],
  }).records.map((record) => record.event)
  const bashCall = codexEvents.find((event) => event.type === 'tool/call' && event.data.name === 'bash')
  assert.equal(typeof JSON.parse(bashCall.data.arguments).description, 'string')
})
