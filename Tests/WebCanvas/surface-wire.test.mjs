import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'

// Phase 3c surface-wire gates (DESIGN-3C §5): the Phase-2 `SessionSurface`
// payload → dsh right-panel wire mapping must be honest. The fixtures used here
// are the committed Phase-2 expected-surface snapshots
// (`rust/crates/pharos-session/tests/fixtures/surface/*.expected.json`, real
// vendor captures reduced to the contract) plus the 3b real-captured session
// fixture; nothing in this file invents provider data.
import {
  SURFACE_SECTION_ORDER,
  artifactForPath,
  changesDiff,
  changesSummary,
  fileListing,
  fileStat,
  fileText,
  hasData,
  mergeProjectionValues,
  projectRoot,
  resolveWorkspacePath,
  rightPanelTabs,
  sectionOf,
  surfaceProjections,
  terminalEnvironment,
  terminalInfos,
  terminalRetainedStreams,
  terminalSnapshotFrames,
  visibleSections,
} from '../../webui-build/src/pharos-host/map-surface.js'
import {
  base64Of,
  createPharosApi,
  decodeBase64,
  livePharosApi,
  replayPharosApi,
} from '../../webui-build/src/pharos-host/pharos-api.js'
import { createHostGateway, rewriteVendoredBundleUrl } from '../../webui-build/src/pharos-host/dsh-gateway.js'

const root = new URL('../../', import.meta.url)
const readJson = async (relative) => JSON.parse(await readFile(new URL(relative, root), 'utf8'))

const surface = {
  dsh: await readJson('rust/crates/pharos-session/tests/fixtures/surface/dsh-fd9a461c.expected.json'),
  dshSecond: await readJson('rust/crates/pharos-session/tests/fixtures/surface/dsh-02949117.expected.json'),
  codex: await readJson('rust/crates/pharos-session/tests/fixtures/surface/codex-app-server-2.expected.json'),
  cursor: await readJson('rust/crates/pharos-session/tests/fixtures/surface/cursor-acp.expected.json'),
  claude: await readJson('rust/crates/pharos-session/tests/fixtures/surface/claude-init.expected.json'),
}
const rich = await readJson('webui-build/src/pharos-host/fixtures/dsh-rich.json')
const chrome = await readJson('webui-build/src/pharos-host/host-chrome.json')
const dshSessionId = surface.dsh.sessionId
const dshCwd = surface.dsh.sections.projectTree.cwd
const dshArtifact = surface.dsh.sections.artifacts.items[0]

const clone = (value) => JSON.parse(JSON.stringify(value))

/** Real captured artifact bytes for the dsh fixture (content route replay). */
const REPORT_TEXT = '# Workspace report\n\n- report.md was created by the agent\n- hello.txt contains "hi"\n'
const reportArtifactId = dshArtifact.id

/** Copy of the dsh surface with one capability forced to an honest state. */
function surfaceWithCapability(base, section, capability) {
  const next = clone(base)
  const entry = next.capabilities.find((candidate) => candidate.section === section)
  if (entry === undefined) next.capabilities.push({ section, capability, source: base.adapterKind })
  else entry.capability = capability
  return next
}

/** Replay fixture: the real 3b session plus explicit 3c replay keys. */
function replayFixture(options = {}) {
  const fixture = clone(rich)
  const sessionId = options.sessionId ?? dshSessionId
  const sessionSurface = options.surface ?? surface.dsh
  // Clone the caller's surface so one test's mutation cannot leak into another.
  fixture.surface = { [sessionId]: clone(sessionSurface) }
  if (options.trees !== undefined) fixture.trees = { [sessionId]: options.trees }
  if (options.contents !== undefined) fixture.contents = { [sessionId]: options.contents }
  if (options.images !== undefined) fixture.images = { [sessionId]: options.images }
  if (options.commandOutputs !== undefined) fixture.commandOutputs = { [sessionId]: options.commandOutputs }
  if (options.terminalOutput !== undefined) fixture.terminalOutput = { [sessionId]: options.terminalOutput }
  if (options.surfaceEvents !== undefined) fixture.surfaceEvents = { [sessionId]: options.surfaceEvents }
  return fixture
}

const rootTreePage = () => ({
  path: dshCwd,
  entries: [
    { name: 'report.md', path: `${dshCwd}/report.md`, kind: 'file', size: REPORT_TEXT.length },
    { name: 'hello.txt', path: `${dshCwd}/hello.txt`, kind: 'file', size: 3 },
    { name: 'src', path: `${dshCwd}/src`, kind: 'dir' },
    { name: 'notes.md', path: `${dshCwd}/notes.md`, kind: 'symlink' },
  ],
  truncated: false,
})

const defaultTrees = () => ({ [dshCwd]: rootTreePage() })

const defaultContents = () => ({ [reportArtifactId]: { content: { text: REPORT_TEXT, contentType: 'text/markdown' } } })

const defaultTerminalOutput = () => ({
  [surface.dsh.sections.terminal.recentCommands[0].id]:
    surface.dsh.sections.terminal.recentCommands[0].outputPreview,
})

async function makeGateway(options = {}) {
  const fixture = replayFixture({
    surface: options.surface ?? surface.dsh,
    trees: options.trees ?? defaultTrees(),
    contents: options.contents ?? defaultContents(),
    terminalOutput: options.terminalOutput ?? defaultTerminalOutput(),
    images: options.images,
    commandOutputs: options.commandOutputs,
    surfaceEvents: options.surfaceEvents,
  })
  const api = replayPharosApi(fixture)
  const gateway = createHostGateway({ api, chrome, home: '/home/box', debug: false })
  await gateway.handleUnaryForTest('session/list', {})
  return { gateway, api, fixture }
}

// ---------------------------------------------------------------------------
// Pure mappers (DESIGN-3C §3.1, §5)
// ---------------------------------------------------------------------------

test('surface section order is the contract order and visible sections are real data only', () => {
  assert.deepEqual(SURFACE_SECTION_ORDER, [
    'terminal',
    'projectTree',
    'git',
    'artifacts',
    'images',
    'documents',
    'plan',
    'todos',
    'goal',
    'contextUsage',
    'cost',
    'model',
    'mcpServers',
    'subagents',
    'preview',
    'sessionStatus',
    'chrome',
  ])
  assert.deepEqual(visibleSections(surface.dsh), [
    'terminal',
    'projectTree',
    'artifacts',
    'plan',
    'todos',
    'contextUsage',
    'model',
    'sessionStatus',
  ])
  for (const name of visibleSections(surface.dsh)) {
    assert.notEqual(sectionOf(surface.dsh, name), null, `${name} payload is present`)
  }
  // The dsh surface has no git/images/documents/goal/preview payload at all.
  for (const name of ['git', 'images', 'documents', 'goal', 'preview', 'subagents', 'mcpServers']) {
    assert.equal(sectionOf(surface.dsh, name), null, `${name} stays hidden without data`)
  }
})

test('a provider without a capability never produces its tab/section (codex/cursor contrast)', () => {
  const codexSections = visibleSections(surface.codex)
  assert.ok(codexSections.includes('terminal'))
  assert.ok(codexSections.includes('projectTree'))
  assert.equal(codexSections.includes('documents'), false, 'codex documents is unsupported')
  assert.equal(codexSections.includes('preview'), false, 'codex preview is unsupported')
  assert.equal(codexSections.includes('chrome'), false, 'codex chrome is unsupported')
  assert.equal(codexSections.includes('todos'), false, 'codex todos is unverified')
  const codexKinds = rightPanelTabs(surface.codex).map((tab) => tab.kind)
  assert.equal(codexKinds.includes('pharos:preview'), false)
  assert.equal(codexKinds.includes('pharos:todos'), false)

  const cursorKinds = rightPanelTabs(surface.cursor).map((tab) => tab.kind)
  assert.equal(cursorKinds.includes('pharos:git'), false, 'cursor has no structured git state')
  assert.equal(cursorKinds.includes('pharos:goal'), false, 'cursor has no goal')
  assert.equal(cursorKinds.includes('pharos:preview'), false, 'cursor has no preview')
  assert.equal(rightPanelTabs(surface.cursor).length > 0, true)
})

test('an unsupported capability hides a payload the backend still sent (defence in depth)', () => {
  const inconsistent = surfaceWithCapability(surface.dsh, 'git', 'unsupported')
  // Even if a section object appears, the capability gate hides it.
  inconsistent.sections.git = {
    isRepo: true,
    branch: 'main',
    worktree: dshCwd,
    changed: 1,
    staged: 0,
    untracked: 0,
  }
  assert.equal(sectionOf(inconsistent, 'git'), null)
  assert.equal(visibleSections(inconsistent).includes('git'), false)
  assert.equal(rightPanelTabs(inconsistent).some((tab) => tab.kind === 'pharos:git'), false)
  const derived = surfaceWithCapability(surface.dsh, 'git', 'derived')
  derived.sections.git = { isRepo: true, branch: 'main', derivedFrom: 'host-git', changed: 0, staged: 0, untracked: 0 }
  assert.equal(visibleSections(derived).includes('git'), true, 'derived sections stay visible')
})

test('empty section shells are not data: no tab for an empty plan/todos/git/cost', () => {
  const empty = clone(surface.dsh)
  empty.sections.plan = { active: false, pending: false, entries: [], revision: 1 }
  empty.sections.todos = { items: [], fullReplace: true, revision: 1 }
  empty.sections.git = { isRepo: false, changed: 0, staged: 0, untracked: 0, revision: 1 }
  empty.capabilities.push({ section: 'git', capability: 'supported', source: 'dsh' })
  empty.sections.cost = { totalUsd: undefined, quota: [], turnCosts: [{ turnId: 't1', tokens: 120 }], revision: 1 }
  empty.capabilities.push({ section: 'cost', capability: 'supported', source: 'dsh' })
  for (const name of ['plan', 'todos', 'git', 'cost']) {
    assert.equal(hasData(empty, name), false, `${name} with an empty shell is hidden`)
    assert.equal(sectionOf(empty, name), null)
  }
  const kinds = rightPanelTabs(empty).map((tab) => tab.kind)
  for (const kind of ['pharos:plan', 'pharos:todos', 'pharos:git', 'pharos:cost']) {
    assert.equal(kinds.includes(kind), false, `${kind} must not be listed`)
  }
})

test('cost is only ever the vendor field: tokens never become a cost tab or a USD value', () => {
  const costless = clone(surface.dsh)
  // dsh reports token usage but no vendor cost payload: no cost tab, no cost key.
  costless.capabilities.push({ section: 'cost', capability: 'supported', source: 'dsh' })
  assert.equal(hasData(costless, 'cost'), false)
  assert.equal(rightPanelTabs(costless).some((tab) => tab.kind === 'pharos:cost'), false)
  const projections = JSON.stringify(surfaceProjections(costless, rich.sessions[0])).toLowerCase()
  assert.equal(projections.includes('cost'), false)
  assert.equal(projections.includes('usd'), false)
  // A real vendor zero is data (claude capture) and may surface, still from the vendor field only.
  assert.equal(hasData(surface.claude, 'cost'), true)
  assert.equal(surface.claude.sections.cost.totalUsd, 0)
  assert.equal(rightPanelTabs(surface.claude).some((tab) => tab.kind === 'pharos:cost'), true)
  // Codex has no USD but real vendor quota/credits; the tab is backed by that vendor data.
  assert.equal(hasData(surface.codex, 'cost'), true)
  assert.equal(surface.codex.sections.cost.totalUsd, undefined)
})

test('rightPanelTabs follows the R2.5 priority order for the real dsh surface', () => {
  const tabs = rightPanelTabs(surface.dsh)
  assert.deepEqual(
    tabs.map((tab) => tab.kind),
    [
      'terminal',
      'files',
      'pharos:artifacts',
      'pharos:plan',
      'pharos:todos',
      'pharos:usage',
      'pharos:model',
      'pharos:status',
    ],
  )
  assert.deepEqual(
    tabs.map((tab) => tab.priority),
    [1, 2, 4, 5, 6, 8, 10, 13],
  )
  for (const tab of tabs) {
    assert.equal(typeof tab.label, 'string')
    assert.ok(tab.label.length > 0)
    assert.equal(tab.source, 'dsh')
  }
})

test('fileListing is root-relative, maps directory kinds and respects truncated', () => {
  const page = { ...rootTreePage(), truncated: true }
  const listing = fileListing(surface.dsh, dshCwd, page)
  assert.equal(listing.path, '', 'the workspace root is the empty workspace path')
  assert.deepEqual(
    listing.entries.map((entry) => [entry.name, entry.type]),
    [
      ['report.md', 'file'],
      ['hello.txt', 'file'],
      ['src', 'directory'],
      ['notes.md', 'other'],
    ],
  )
  assert.equal(listing.entries[0].size, REPORT_TEXT.length)
  assert.equal(listing.truncated, true, 'the backend cap is surfaced, never silently dropped')
  const nested = fileListing(surface.dsh, `${dshCwd}/src`, {
    path: `${dshCwd}/src`,
    entries: [{ name: 'app.py', path: `${dshCwd}/src/app.py`, kind: 'file', size: 56 }],
    truncated: false,
  })
  assert.equal(nested.path, 'src')
  assert.deepEqual(nested.entries, [{ name: 'app.py', type: 'file', size: 56 }])
  const missing = fileListing(surface.dsh, dshCwd, null)
  assert.deepEqual(missing, { path: '', entries: [], truncated: false })
  assert.equal(projectRoot(surface.dsh), dshCwd)
  assert.equal(resolveWorkspacePath(surface.dsh, 'src/app.py'), `${dshCwd}/src/app.py`)
})

test('artifactForPath/fileStat/fileText serve the real artifact rows only', () => {
  assert.equal(artifactForPath(surface.dsh, dshArtifact.path)?.id, reportArtifactId)
  assert.equal(artifactForPath(surface.dsh, 'src/app.py'), null, 'non-artifact files have no surface route')
  const artifact = artifactForPath(surface.dsh, dshArtifact.path)
  const stat = fileStat(surface.dsh, dshArtifact.path, artifact, REPORT_TEXT.length)
  assert.equal(stat.absolutePath, dshArtifact.path)
  assert.equal(stat.bytes, REPORT_TEXT.length)
  assert.equal(typeof stat.version, 'string')
  assert.match(stat.version, new RegExp(`surface-${surface.dsh.revision}`))

  const text = fileText(surface.dsh, dshArtifact.path, REPORT_TEXT, 1, 2)
  assert.equal(text.offset, 1)
  assert.equal(text.lines, 2)
  assert.equal(text.text, '# Workspace report\n')
  assert.equal(text.eof, false)
  const tail = fileText(surface.dsh, dshArtifact.path, REPORT_TEXT, 3, 100)
  assert.equal(tail.eof, true)
  // A final "\n" terminates the last line instead of starting an empty one.
  assert.equal(fileText(surface.dsh, dshArtifact.path, 'a\n', 1, 10).lines, 1)
  assert.equal(fileText(surface.dsh, dshArtifact.path, '', 1, 10).lines, 0)
})

test('terminal mappers use only the real retained surface streams (read-only frames)', () => {
  const infos = terminalInfos(surface.dsh)
  const runs = surface.dsh.sections.terminal.recentCommands
  assert.equal(infos.length, runs.length)
  assert.deepEqual(
    infos.map((info) => info.id),
    runs.map((run) => run.id),
  )
  assert.equal(infos[0].title, runs[0].command)
  assert.equal(infos[0].exitCode, runs[0].exitCode)
  assert.equal(infos[0].state, 'exited')
  assert.deepEqual(infos[0].shell.args, [])
  // The shell path is unknown (Pharos captured the command, not the binary): it
  // stays empty instead of inventing an executable path.
  assert.equal(infos[0].shell.path, '')
  assert.equal(terminalEnvironment(surface.dsh).cwd, dshCwd)
  assert.deepEqual(terminalRetainedStreams(surface.dsh).map((stream) => stream.info.id), infos.map((i) => i.id))

  const frames = terminalSnapshotFrames(surface.dsh, infos[0].id, 'real captured output\n')
  assert.equal(frames.length, 1)
  assert.equal(frames[0].type, 'snapshot')
  assert.equal(frames[0].writable, false, 'Pharos has no PTY control')
  assert.equal(frames[0].screen, 'real captured output\r\n', 'xterm screens use CRLF line endings')
  assert.equal(frames[0].screen.replace(/\r/g, ''), 'real captured output\n', 'no other byte is fabricated')
  assert.deepEqual(terminalSnapshotFrames(surface.dsh, 'not-a-stream', 'x'), [])
})

test('surfaceProjections map real vendor fields and never synthesize cost/sessionStats', () => {
  const values = surfaceProjections(surface.dsh, rich.sessions[0])
  assert.deepEqual(values.plan, { active: true, pending: false })
  assert.equal(values.todos.length, surface.dsh.sections.todos.items.length)
  assert.deepEqual(values.todos[0], { content: surface.dsh.sections.todos.items[0].text, status: 'completed' })
  assert.deepEqual(values.modelSelection.lastUsed, {
    provider: surface.dsh.sections.model.provider,
    model: surface.dsh.sections.model.model,
  })
  assert.equal(values.workingDirectory, dshCwd)
  assert.equal(values.title, surface.dsh.sections.sessionStatus.title)
  // dsh's contextUsage carries only a window (no tokens): no tokenUsage is invented.
  assert.equal('tokenUsage' in values, false)
  assert.deepEqual(values.contextPressure, { contextWindow: surface.dsh.sections.contextUsage.contextWindow })
  assert.equal('cost' in values, false)
  assert.equal(JSON.stringify(values).toLowerCase().includes('usd'), false)

  // Codex reports real vendor token counts: they map through the dsh wire views.
  const codexValues = surfaceProjections(surface.codex, {})
  assert.deepEqual(codexValues.tokenUsage, {
    uncachedInputTokens: surface.codex.sections.contextUsage.inputTokens,
    outputTokens: surface.codex.sections.contextUsage.outputTokens,
    cacheReadTokens: surface.codex.sections.contextUsage.cachedInputTokens,
    cacheWriteTokens: 0,
  })
  assert.equal(codexValues.contextPressure.pressureTokens, surface.codex.sections.contextUsage.usedTokens)
  assert.equal(codexValues.contextPressure.contextWindow, surface.codex.sections.contextUsage.contextWindow)
})

test('mergeProjectionValues lets the surface win only where it carries data', () => {
  const base = { plan: { active: false, pending: false }, tokenUsage: { uncachedInputTokens: 7 }, title: 'base' }
  const merged = mergeProjectionValues(base, { plan: { active: true, pending: false }, title: undefined })
  assert.deepEqual(merged.plan, { active: true, pending: false })
  assert.equal(merged.title, 'base', 'an undefined surface value never erases the 3b value')
  assert.equal(merged.tokenUsage.uncachedInputTokens, 7)
})

test('a real goal section maps the dsh goal projection; a phase-only shell is not a goal', () => {
  const withGoal = clone(surface.dsh)
  withGoal.capabilities.push({ section: 'goal', capability: 'supported', source: 'dsh' })
  withGoal.sections.goal = {
    goal: { objective: 'Ship the 3c right panel', status: 'active' },
    phase: 'active',
    roundsStarted: 2,
    maxRounds: 10,
    revision: 3,
    updatedAt: surface.dsh.generatedAt,
  }
  assert.equal(hasData(withGoal, 'goal'), true)
  assert.equal(rightPanelTabs(withGoal).some((tab) => tab.kind === 'pharos:goal'), true)
  const values = surfaceProjections(withGoal, {})
  assert.equal(values.goal.goal.objective, 'Ship the 3c right panel')
  assert.equal(values.goal.goal.phase, 'active')
  assert.equal(values.goal.roundsStarted, 2)
  assert.equal(values.goal.goal.maxGoalRounds, 10)
  // A phase string without a current-goal object is not a goal (dsh would say null).
  const phaseOnly = clone(withGoal)
  phaseOnly.sections.goal = { phase: 'paused', revision: 4, updatedAt: surface.dsh.generatedAt }
  assert.equal(hasData(phaseOnly, 'goal'), false)
  assert.equal('goal' in surfaceProjections(phaseOnly, {}), false)
})

test('changes-review side mappers derive only from surface artifacts and never invent a diff', () => {
  const summary = changesSummary(surface.dsh, 7)
  assert.equal(summary.seq, 7)
  assert.equal(summary.revision, surface.dsh.revision)
  assert.equal(summary.files.length, surface.dsh.sections.artifacts.items.length)
  assert.equal(summary.files[0].path, dshArtifact.path)
  assert.equal(changesSummary(clone({ ...surface.claude, sections: {} }), 1), null)
  assert.equal(changesDiff(surface.dsh, 7, 0), null, 'diff bodies are lazy; no hunks in the snapshot')
})

// ---------------------------------------------------------------------------
// pharos-api replay + live transports (DESIGN-3C §3.2)
// ---------------------------------------------------------------------------

test('replay source serves every 3c key exactly as injected', async () => {
  const commandRun = surface.dsh.sections.terminal.recentCommands[0]
  const fixture = replayFixture({
    trees: defaultTrees(),
    contents: {
      [reportArtifactId]: { content: { text: REPORT_TEXT, contentType: 'text/markdown' }, diff: '--- a\n+++ b\n' },
      'diff-only-artifact': { diff: '--- a\n+++ b\n@@ -1 +1 @@\n-old\n+new\n' },
    },
    images: { 'img-1': { base64: base64Of(new Uint8Array([1, 2, 3])), contentType: 'image/png' } },
    commandOutputs: {
      [commandRun.id]: {
        commandId: commandRun.id,
        offset: 0,
        limit: 1024,
        totalBytes: 9,
        returnedBytes: 9,
        truncated: false,
        evicted: false,
        lossy: false,
        content: 'real text',
        hasMore: false,
      },
    },
    terminalOutput: { [commandRun.id]: commandRun.outputPreview },
    surfaceEvents: [{ eventType: 'session.surface.ready', sessionId: dshSessionId, revision: surface.dsh.revision }],
  })
  const api = replayPharosApi(fixture)
  assert.equal(api.mode, 'replay')
  assert.equal((await api.surface(dshSessionId)).revision, surface.dsh.revision)
  assert.equal(await api.surface('missing-session'), null)
  const page = await api.tree(dshSessionId, dshCwd)
  assert.equal(page.entries[0].name, 'report.md')
  assert.equal(await api.tree(dshSessionId, '/outside'), null)
  const content = await api.content(dshSessionId, reportArtifactId, 'content')
  assert.equal(Buffer.from(content.bytes).toString('utf8'), REPORT_TEXT)
  assert.equal(content.contentType, 'text/markdown')
  const diff = await api.content(dshSessionId, reportArtifactId, 'diff')
  assert.equal(Buffer.from(diff.bytes).toString('utf8'), '--- a\n+++ b\n')
  assert.equal(diff.contentType, 'text/x-diff')
  // A diff-only artifact honestly has no content bytes.
  assert.equal(await api.content(dshSessionId, 'diff-only-artifact', 'content'), null)
  const image = await api.image(dshSessionId, 'img-1')
  assert.deepEqual([...image.bytes], [1, 2, 3])
  assert.equal(image.contentType, 'image/png')
  const output = await api.commandOutput(dshSessionId, commandRun.id)
  assert.equal(output.content, 'real text')
  const frames = []
  api.openSurfaceStream(dshSessionId, 0, { onFrame: (frame) => frames.push(frame) })
  assert.equal(frames[0].eventType, 'session.surface.ready')
  const terminalFrames = []
  api.openTerminalStream(dshSessionId, commandRun.id, { onFrame: (frame) => terminalFrames.push(frame) })
  assert.equal(terminalFrames[0].eventType, 'terminal.attached')
  const streamedText = terminalFrames
    .filter((frame) => frame.eventType === 'terminal.output')
    .map((frame) => Buffer.from(decodeBase64(frame.chunkBase64)).toString('utf8'))
    .join('')
  assert.equal(streamedText, commandRun.outputPreview, 'attach streams the real captured bytes only')
})

test('the live transport uses exactly the Phase-2 surface routes (no invented endpoints)', async () => {
  const calls = []
  const sockets = []
  class FakeWebSocket {
    constructor(url) {
      this.url = url
      this.readyState = 1
      sockets.push(this)
    }
    close() {}
  }
  const ok = (body) =>
    new Response(JSON.stringify(body), { status: 200, headers: { 'content-type': 'application/json' } })
  const api = livePharosApi({
    fetch: async (url, init) => {
      calls.push({ url, method: init?.method ?? 'GET' })
      if (String(url).includes('/surface/content/')) {
        return new Response(new Uint8Array([104, 105]), { status: 200, headers: { 'content-type': 'text/plain' } })
      }
      if (String(url).includes('/surface/images/')) {
        return new Response(new Uint8Array([1]), { status: 200, headers: { 'content-type': 'image/png' } })
      }
      return ok({ ok: true })
    },
    WebSocket: FakeWebSocket,
    base: '',
  })
  await api.surface('s 1')
  await api.tree('s 1', '/ws dir')
  await api.content('s 1', 'art 1', 'diff')
  await api.image('s 1', 'img 1')
  await api.commandOutput('s 1', 'cmd 1', 0, 32)
  api.openSurfaceStream('s 1', 7, { onFrame() {} })
  api.openTerminalStream('s 1', 'stream 1', { onFrame() {} })
  assert.deepEqual(
    calls.map((call) => call.url),
    [
      '/api/v1/sessions/s%201/surface',
      '/api/v1/sessions/s%201/surface/tree?path=%2Fws%20dir',
      '/api/v1/sessions/s%201/surface/content/art%201?as=diff',
      '/api/v1/sessions/s%201/surface/images/img%201',
      '/api/v1/sessions/s%201/surface/commands/cmd%201/output?offset=0&limit=32',
    ],
  )
  assert.equal(sockets.length, 2)
  assert.match(sockets[0].url, /\/api\/v1\/sessions\/s%201\/surface\/stream\?sinceRevision=7$/)
  assert.match(sockets[1].url, /\/api\/v1\/sessions\/s%201\/terminal\/stream%201$/)
})

test('a live 404 surface route answers null (honest absence, not an empty fake surface)', async () => {
  const api = livePharosApi({
    fetch: async () =>
      new Response(JSON.stringify({ error: { code: 'sessionSurfaceNotFound', message: 'no surface' } }), {
        status: 404,
        headers: { 'content-type': 'application/json' },
      }),
    WebSocket: class {},
  })
  assert.equal(await api.surface('s'), null)
  assert.equal(await api.content('s', 'a', 'content'), null)
  assert.equal(await api.image('s', 'i'), null)
  // A real error still throws instead of turning into data.
  const failing = livePharosApi({
    fetch: async () =>
      new Response(JSON.stringify({ error: { code: 'backendError', message: 'boom' } }), {
        status: 500,
        headers: { 'content-type': 'application/json' },
      }),
    WebSocket: class {},
  })
  await assert.rejects(() => failing.surface('s'), (error) => error.code === 'backendError')
})

test('createPharosApi stays live without an explicit replay object', () => {
  assert.equal(createPharosApi({ fetch: async () => new Response('{}'), WebSocket: class {} }).mode, 'live')
})

// ---------------------------------------------------------------------------
// Gateway unary + mux handlers (DESIGN-3C §3.3, §4)
// ---------------------------------------------------------------------------

test('gateway caches the surface, notifies onSurface and refetches on refreshSurface', async () => {
  const { gateway, fixture } = await makeGateway()
  const seen = []
  const dispose = gateway.onSurface((sessionId, value) => seen.push({ sessionId, revision: value?.revision ?? null }))
  const loaded = await gateway.surfaceFor(dshSessionId)
  assert.equal(loaded.revision, surface.dsh.revision)
  assert.deepEqual(seen, [{ sessionId: dshSessionId, revision: surface.dsh.revision }])
  await gateway.surfaceFor(dshSessionId)
  assert.equal(seen.length, 1, 'the cached surface is not refetched on every call')
  fixture.surface[dshSessionId].revision = surface.dsh.revision + 1
  await gateway.refreshSurface(dshSessionId)
  assert.equal(seen.at(-1).revision, surface.dsh.revision + 1)
  const plan = await gateway.rightPanelPlan(dshSessionId)
  assert.deepEqual(plan.map((tab) => tab.kind), rightPanelTabs(surface.dsh).map((tab) => tab.kind))
  dispose()
})

test('workspaceFiles/list maps a real tree page and answers missing/unsupported dirs honestly', async () => {
  const { gateway } = await makeGateway()
  const listing = await gateway.handleUnaryForTest('workspaceFiles/list', {
    workspaceFileScopeId: dshSessionId,
    path: dshCwd,
  })
  assert.equal(listing.path, '')
  assert.deepEqual(listing.entries.map((entry) => entry.name), ['report.md', 'hello.txt', 'src', 'notes.md'])
  assert.deepEqual(listing.entries.map((entry) => entry.type), ['file', 'file', 'directory', 'other'])
  await assert.rejects(
    () => gateway.handleUnaryForTest('workspaceFiles/list', { workspaceFileScopeId: dshSessionId, path: '/nope' }),
    (error) => error.code === 'workspace-file/not-found' && error.details.path === '/nope',
  )
  // A session whose surface has no projectTree data cannot list anything.
  const noTree = clone(surface.dsh)
  noTree.sections.projectTree = undefined
  const built = await makeGateway({ surface: noTree, trees: {} })
  await assert.rejects(
    () =>
      built.gateway.handleUnaryForTest('workspaceFiles/list', {
        workspaceFileScopeId: dshSessionId,
        path: dshCwd,
      }),
    (error) => error.code === 'sectionUnsupported',
  )
})

test('workspaceFiles read/stat/readBytes serve real artifact bytes and refuse everything else', async () => {
  const { gateway } = await makeGateway()
  const stat = await gateway.handleUnaryForTest('workspaceFiles/stat', {
    workspaceFileScopeId: dshSessionId,
    path: dshArtifact.path,
  })
  assert.equal(stat.absolutePath, dshArtifact.path)
  assert.equal(stat.bytes, REPORT_TEXT.length)

  const read = await gateway.handleUnaryForTest('workspaceFiles/read', {
    workspaceFileScopeId: dshSessionId,
    path: dshArtifact.path,
    range: { offset: 1, limit: 1 },
  })
  assert.equal(read.text, '# Workspace report')
  assert.equal(read.lines, 1)
  assert.equal(read.eof, false)

  const bytes = await gateway.handleUnaryBinaryForTest('workspaceFiles/readBytes', {
    workspaceFileScopeId: dshSessionId,
    path: dshArtifact.path,
  })
  assert.equal(Buffer.from(bytes.bytes).toString('utf8'), REPORT_TEXT)
  assert.deepEqual(bytes.path, ['data'])
  assert.equal(bytes.value.data, null, 'the binary transport replaces the null placeholder')
  assert.equal(bytes.value.bytes, REPORT_TEXT.length)
  assert.equal(bytes.value.eof, true)

  for (const method of ['workspaceFiles/stat', 'workspaceFiles/read', 'workspaceFiles/readBytes']) {
    await assert.rejects(
      () => gateway.handleUnaryForTest(method, { workspaceFileScopeId: dshSessionId, path: `${dshCwd}/untracked.txt` }),
      (error) => error.code === 'workspace-file/not-found',
      `${method} must not fake bytes for a non-artifact path`,
    )
  }
})

test('a diff-only artifact answers no content bytes (artifactNotFound honesty carried to workspaceFiles)', async () => {
  const codexArtifact = surface.codex.sections.artifacts.items[0]
  const fixture = replayFixture({
    surface: surface.codex,
    contents: { [codexArtifact.id]: { diff: '--- a/notes.md\n+++ b/notes.md\n@@ -0,0 +1 @@\n+note\n' } },
  })
  // Use the codex artifact path with the dsh session fixture's real session row:
  // the path only has to match the surface artifact list.
  const gateway = createHostGateway({ api: replayPharosApi(fixture), chrome, home: '/home/box' })
  await gateway.handleUnaryForTest('session/list', {})
  const diff = await gateway.api.content(dshSessionId, codexArtifact.id, 'diff')
  assert.match(Buffer.from(diff.bytes).toString('utf8'), /\+note/)
  assert.equal(await gateway.api.content(dshSessionId, codexArtifact.id, 'content'), null)
  for (const method of ['workspaceFiles/read', 'workspaceFiles/readBytes']) {
    await assert.rejects(
      () =>
        gateway.handleUnaryForTest(method, {
          workspaceFileScopeId: dshSessionId,
          path: codexArtifact.path,
        }),
      (error) => error.code === 'workspace-file/not-found',
    )
  }
  const stat = await gateway.handleUnaryForTest('workspaceFiles/stat', {
    workspaceFileScopeId: dshSessionId,
    path: codexArtifact.path,
  })
  assert.equal(stat.absolutePath, codexArtifact.path)
  assert.equal('bytes' in stat, false, 'a diff-only artifact has no proven content size')
})

test('terminal/create attaches read-only to a real retained stream, never a fake shell', async () => {
  const { gateway } = await makeGateway()
  const environment = await gateway.handleUnaryForTest('terminal/environment', { agentId: dshSessionId })
  assert.equal(environment.cwd, dshCwd)
  assert.equal(environment.maxCols, 500)
  // No real shell path is carried by this capture: the honest answer is [].
  assert.deepEqual(await gateway.handleUnaryForTest('terminal/shells', { agentId: dshSessionId }), [])
  const runs = surface.dsh.sections.terminal.recentCommands
  const first = await gateway.handleUnaryForTest('terminal/create', {
    agentId: dshSessionId,
    request: { id: 'binding-1', cols: 80, rows: 24 },
  })
  assert.equal(first.id, runs.at(-1).id, 'newest retained surface stream is attached first')
  assert.equal(first.title, runs.at(-1).command)
  assert.equal(first.exitCode, runs.at(-1).exitCode)
  assert.equal(first.state, 'exited')
  // Idempotent for the same caller identity.
  const again = await gateway.handleUnaryForTest('terminal/create', {
    agentId: dshSessionId,
    request: { id: 'binding-1', cols: 80, rows: 24 },
  })
  assert.deepEqual(again, first)
  const second = await gateway.handleUnaryForTest('terminal/create', {
    agentId: dshSessionId,
    request: { id: 'binding-2', cols: 80, rows: 24 },
  })
  assert.notEqual(second.id, first.id, 'a second terminal claims a different real stream')
  const ids = new Set([first.id, second.id])
  assert.ok([...ids].every((id) => runs.some((run) => run.id === id)))

  // A session with no retained terminal/command data must answer terminal/unavailable.
  const emptySurface = clone(surface.dsh)
  emptySurface.sections.terminal = { sessions: [], recentCommands: [], truncated: false, revision: 1 }
  const empty = await makeGateway({ surface: emptySurface, terminalOutput: {} })
  await assert.rejects(
    () =>
      empty.gateway.handleUnaryForTest('terminal/create', {
        agentId: dshSessionId,
        request: { id: 'binding-x', cols: 80, rows: 24 },
      }),
    (error) => error.code === 'terminal/unavailable',
  )
})

test('terminal shells come from real surface sessions only', async () => {
  const withShell = clone(surface.dsh)
  withShell.sections.terminal.sessions = [
    {
      id: 'tty-real-1',
      title: 'captured shell',
      cwd: dshCwd,
      shell: '/bin/bash',
      cols: 120,
      rows: 30,
      state: 'running',
      exitCode: null,
    },
  ]
  const { gateway } = await makeGateway({
    surface: withShell,
    terminalOutput: { 'tty-real-1': 'real pty output\n' },
  })
  assert.deepEqual(await gateway.handleUnaryForTest('terminal/shells', { agentId: dshSessionId }), [
    { path: '/bin/bash', args: [], name: 'bash' },
  ])
  const info = await gateway.handleUnaryForTest('terminal/create', {
    agentId: dshSessionId,
    request: { id: 'pty-binding', cols: 120, rows: 30 },
  })
  assert.equal(info.id, 'tty-real-1')
  assert.equal(info.shell.path, '/bin/bash')
  const frames = await gateway.openStreamForTest('attach-1', 'terminal/attach', {
    agentId: dshSessionId,
    id: 'tty-real-1',
  })
  const values = frames.map((frame) => frame.value)
  assert.equal(values[0].type, 'snapshot')
  assert.equal(values[0].writable, false)
  assert.equal(values[0].info.id, 'tty-real-1')
  const streamed = values
    .filter((value) => value.type === 'output')
    .map((value) => value.data)
    .join('')
  assert.equal(streamed, 'real pty output\r\n', 'only the captured bytes are streamed (CRLF for xterm display)')
  assert.equal(streamed.replace(/\r/g, ''), 'real pty output\n')
})

test('terminal/attach streams real retained bytes read-only and acks input with refusal', async () => {
  const { gateway } = await makeGateway()
  const run = surface.dsh.sections.terminal.recentCommands[0]
  const frames = await gateway.openStreamForTest('attach-2', 'terminal/attach', {
    agentId: dshSessionId,
    id: run.id,
  })
  const values = frames.map((frame) => frame.value)
  assert.equal(values[0].type, 'snapshot')
  assert.equal(values[0].writable, false)
  assert.equal(values[0].screen, '', 'the screen is empty until real output arrives — never fabricated')
  assert.equal(values[0].info.id, run.id)
  assert.equal(values[0].info.title, run.command)
  const streamed = values
    .filter((value) => value.type === 'output')
    .map((value) => value.data)
    .join('')
  assert.equal(
    streamed.replace(/\r\n/g, '\n'),
    run.outputPreview,
    'the streamed text is exactly the captured bytes (line endings only normalized)',
  )
  assert.equal(streamed.includes('\r\n'), run.outputPreview.includes('\n'), 'xterm rows get CRLF line endings')
  assert.equal(streamed.replace(/\r/g, ''), run.outputPreview.replace(/\r/g, ''))
  assert.deepEqual(gateway.sendUplinkForTest('attach-2', { type: 'write', sequence: 4, data: 'rm -rf' }), [
    { type: 'ack', sequence: 4, refusal: 'read-only' },
  ])
  const unknown = await gateway.openStreamForTest('attach-3', 'terminal/attach', {
    agentId: dshSessionId,
    id: 'no-such-terminal',
  })
  assert.equal(unknown[0].type, 'error')
  assert.equal(unknown[0].error.code, 'terminal/unavailable')
})

test('session/follow and session/projections carry the merged real surface projections', async () => {
  const { gateway } = await makeGateway()
  const follow = await gateway.openStreamForTest('follow-1', 'session/follow', {
    request: { address: { kind: 'session', sessionId: dshSessionId }, activate: true, assistantStream: true },
  })
  const snapshot = follow[0].value
  assert.equal(snapshot.type, 'snapshot')
  assert.ok(snapshot.records.length > 100, 'the 3b transcript records are unchanged')
  // Surface plan wins over the 3b empty default; todos/usage come from real data.
  assert.deepEqual(snapshot.projections.values.plan, { active: true, pending: false })
  assert.equal(snapshot.projections.values.todos.length, surface.dsh.sections.todos.items.length)
  assert.equal(snapshot.projections.values.workingDirectory, dshCwd)
  assert.equal(JSON.stringify(snapshot.projections.values).toLowerCase().includes('cost'), false)

  const projections = await gateway.handleUnaryForTest('session/projections', {
    request: { sessionId: dshSessionId },
  })
  assert.equal(projections.kind, 'sequenced')
  assert.ok(projections.asOfSeq > 0)
  assert.deepEqual(projections.values.plan, { active: true, pending: false })
  assert.equal(projections.values.modelSelection.lastUsed.model, surface.dsh.sections.model.model)
})

test('surface updates drive workspaceFiles/changes artifact frames and observeProjections deltas', async () => {
  const { gateway, fixture } = await makeGateway()
  const changes = await gateway.openStreamForTest(
    'watch-1',
    'workspaceFiles/changes',
    { workspaceFileScopeId: dshSessionId, path: dshCwd },
    { keep: true },
  )
  assert.deepEqual(
    changes.map((frame) => frame.value),
    [{ kind: 'ready' }],
  )
  const observed = await gateway.openStreamForTest(
    'obs-1',
    'session/observeProjections',
    { request: { sessionId: dshSessionId } },
    { keep: true },
  )
  assert.deepEqual(observed.map((frame) => frame.value.type), ['ready'])

  // A real surface revision change (as the surface WS reports it).
  const next = clone(surface.dsh)
  next.revision = surface.dsh.revision + 1
  next.sections.plan = { ...next.sections.plan, active: false, pending: true }
  next.sections.artifacts.items.push({
    id: 'new-artifact',
    path: `${dshCwd}/new.txt`,
    change: 'added',
    binary: false,
    oversized: false,
    hasDiff: false,
  })
  fixture.surface[dshSessionId] = next
  await gateway.refreshSurface(dshSessionId)
  await new Promise((resolve) => setTimeout(resolve, 10))

  const changeFrames = changes.filter((frame) => frame.value?.kind === 'change').map((frame) => frame.value.change)
  assert.ok(
    changeFrames.some((change) => change.absolutePath === `${dshCwd}/new.txt`),
    'the artifact change is reported to the files tree',
  )
  assert.ok(changeFrames.every((change) => typeof change.absolutePath === 'string'))
  const deltas = observed.filter((frame) => frame.value?.type === 'projection').map((frame) => frame.value)
  assert.equal(deltas.length, 1)
  const keys = deltas[0].changes.map((change) => change.key)
  // Surface refresh may also emit turnOutline (rebuilt from transcript) alongside plan.
  assert.ok(keys.includes('plan'), `expected plan in projection delta keys, got ${JSON.stringify(keys)}`)
  const planChange = deltas[0].changes.find((change) => change.key === 'plan')
  assert.deepEqual(planChange.val, { active: false, pending: true })
  gateway.disposeTestSockets()
})

test('workspaceFiles/changes answers unsupported for a surface without a project tree', async () => {
  const noTree = clone(surface.dsh)
  noTree.sections.projectTree = undefined
  const { gateway } = await makeGateway({ surface: noTree, trees: {}, terminalOutput: {} })
  const frames = await gateway.openStreamForTest('watch-unsupported', 'workspaceFiles/changes', {
    workspaceFileScopeId: dshSessionId,
    path: '/tmp',
  })
  assert.equal(frames[0].type, 'error')
  assert.equal(frames[0].error.code, 'workspace-file/watch-unsupported')
})

test('surface shim preserves session listing and rejects unsupported unary calls', async () => {
  const { gateway } = await makeGateway()
  const sessions = await gateway.handleUnaryForTest('session/list', {})
  assert.equal(sessions.items[0].sessionId, dshSessionId)
  assert.equal(gateway.state.sessions.length, 1)
  await assert.rejects(
    gateway.handleUnaryForTest('commands/list', { agentId: dshSessionId }),
    { code: 'gateway/unsupported' },
  )
})

test('boot bundle transport resolves dsh lazy chunks onto the byte-vendored tree', async () => {
  // Real clients derive lazy chunks (xterm body, document preview) from the
  // boot graph entry URL and require the dsh one-resource combo form; Pharos's
  // vendor layout is one unscoped directory per package.
  assert.equal(
    rewriteVendoredBundleUrl('vendor/dsh/plugins/??@deepseek-ai/dsh-client-ui-sidebar-terminal/client.js&rev=abc'),
    'vendor/dsh/plugins/dsh-client-ui-sidebar-terminal/client.js?rev=abc',
  )
  assert.equal(
    rewriteVendoredBundleUrl(
      'vendor/dsh/plugins/@deepseek-ai/dsh-client-ui-sidebar-terminal/client.terminal.js?rev=abc',
    ),
    'vendor/dsh/plugins/dsh-client-ui-sidebar-terminal/client.terminal.js?rev=abc',
  )
  // Plain vendored paths and unrelated assets pass through untouched.
  assert.equal(
    rewriteVendoredBundleUrl('vendor/dsh/plugins/dsh-client-ui-sidebar-terminal/client.js'),
    'vendor/dsh/plugins/dsh-client-ui-sidebar-terminal/client.js',
  )
  assert.equal(rewriteVendoredBundleUrl('plugins/foo/assets/icon.svg'), 'plugins/foo/assets/icon.svg')

  const savedBoot = globalThis.__DSH_BOOT__
  const savedTransport = globalThis.__DSH_TRANSPORT__
  const savedFetch = globalThis.fetch
  const savedWebSocket = globalThis.WebSocket
  globalThis.__DSH_BOOT__ = {
    rev: 'graph-rev',
    entries: [
      {
        id: '@deepseek-ai/dsh-client-ui-sidebar-terminal',
        url: 'vendor/dsh/plugins/dsh-client-ui-sidebar-terminal/client.js',
        rev: 'abc123',
      },
    ],
    batches: [
      {
        phase: 'application',
        url: 'vendor/dsh/plugins/dsh-client-ui-sidebar-terminal/client.js',
        rev: 'abc123',
        entries: ['@deepseek-ai/dsh-client-ui-sidebar-terminal'],
      },
    ],
  }
  delete globalThis.__DSH_TRANSPORT__
  try {
    const { gateway } = await makeGateway()
    gateway.install()
    assert.equal(
      globalThis.__DSH_BOOT__.entries[0].url,
      'vendor/dsh/plugins/??@deepseek-ai/dsh-client-ui-sidebar-terminal/client.js&rev=abc123',
      'the boot row gains the one-resource combo form without touching the batch URL',
    )
    assert.equal(
      globalThis.__DSH_BOOT__.batches[0].url,
      'vendor/dsh/plugins/dsh-client-ui-sidebar-terminal/client.js',
      'the initial-load batch URL stays the real vendored path',
    )
    assert.equal(typeof globalThis.__DSH_TRANSPORT__.loadBundle, 'function')
    gateway.dispose()
  } finally {
    if (savedBoot === undefined) delete globalThis.__DSH_BOOT__
    else globalThis.__DSH_BOOT__ = savedBoot
    if (savedTransport === undefined) delete globalThis.__DSH_TRANSPORT__
    else globalThis.__DSH_TRANSPORT__ = savedTransport
    globalThis.fetch = savedFetch
    globalThis.WebSocket = savedWebSocket
  }
})

test('only the dsh Host Remote wire is intercepted; the live Pharos API passes through', async () => {
  // The Pharos data client runs through the same patched fetch as the dsh Host
  // Remote wire (live mode). `/api/v1/...` is the real Pharos API and must reach
  // the real network stack; only `/api/<namespace>/<method>` is Host wire.
  const { isHostRemotePath } = await import(
    '../../webui-build/src/pharos-host/dsh-gateway.js'
  )
  assert.equal(isHostRemotePath('/api/session/list'), true)
  assert.equal(isHostRemotePath('/api/workspaceFiles/list'), true)
  assert.equal(isHostRemotePath('/api/remote.mux'), false)
  assert.equal(isHostRemotePath('/api/v1/sessions'), false)
  assert.equal(isHostRemotePath('/api/v1/sessions/abc/history'), false)
  assert.equal(isHostRemotePath('/api/v1/sessions/abc/surface/content/x'), false)
  assert.equal(isHostRemotePath('/workspace.html'), false)

  // Through install(): a live Pharos API call must hit the real fetch, while an
  // unknown two-segment Host call is intercepted and returns a typed failure.
  const calls = []
  const savedFetch = globalThis.fetch
  const savedWebSocket = globalThis.WebSocket
  const savedBoot = globalThis.__DSH_BOOT__
  const savedTransport = globalThis.__DSH_TRANSPORT__
  delete globalThis.__DSH_BOOT__
  delete globalThis.__DSH_TRANSPORT__
  globalThis.fetch = async (input) => {
    calls.push(String(typeof input === 'string' ? input : input?.url ?? input))
    return new Response(JSON.stringify([{ sessionId: 'live-session' }]), {
      status: 200,
      headers: { 'content-type': 'application/json' },
    })
  }
  globalThis.WebSocket = class {
    constructor() {
      this.readyState = 0
    }
    close() {}
  }
  try {
    const { gateway } = await makeGateway()
    gateway.install()
    const forwarded = await globalThis.fetch('/api/v1/sessions')
    assert.equal(forwarded.status, 200)
    assert.deepEqual(await forwarded.json(), [{ sessionId: 'live-session' }])
    assert.deepEqual(calls, ['/api/v1/sessions'])
    const unsupported = await globalThis.fetch('/api/commands/list', { method: 'POST', body: JSON.stringify({ rpcId: 'unsupported', payload: { args: {} } }) })
    const envelope = await unsupported.json()
    assert.equal(envelope.rpcId, 'unsupported')
    assert.equal(envelope.result.ok, false)
    assert.equal(envelope.result.error.code, 'gateway/unsupported')
    assert.deepEqual(calls, ['/api/v1/sessions'])
    gateway.dispose()
  } finally {
    globalThis.fetch = savedFetch
    globalThis.WebSocket = savedWebSocket
    if (savedBoot === undefined) delete globalThis.__DSH_BOOT__
    else globalThis.__DSH_BOOT__ = savedBoot
    if (savedTransport === undefined) delete globalThis.__DSH_TRANSPORT__
    else globalThis.__DSH_TRANSPORT__ = savedTransport
  }
})
