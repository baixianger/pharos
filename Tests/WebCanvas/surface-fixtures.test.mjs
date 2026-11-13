import test from 'node:test'
import assert from 'node:assert/strict'
import { readdir, readFile } from 'node:fs/promises'
import { dirname, isAbsolute, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

/**
 * Phase 3c replay-fixture gates (DESIGN-3C.md §3.2 + §3.5).
 *
 * Every committed `webui-build/src/pharos-host/fixtures/phase3c/*.json` must:
 *  - be valid JSON that extends the 3b replay shape with the Phase-3c replay keys;
 *  - keep capability honesty: no `sections` payload without a supported/derived
 *    capability entry, and no payload for unsupported/unverified sections;
 *  - never synthesize cost: `cost.totalUsd` only when it came from a vendor field
 *    (`costSource: "vendor"`), never derived from tokens;
 *  - have every `hasDiff:true` artifact backed by a real diff;
 *  - carry only real, non-empty artifact content (or an honest diff-only artifact);
 *  - have tree pages whose `path` is the map key and whose entries are consistent;
 *  - have real UTF-8 command/terminal output, with byte totals that match the text;
 *  - use one consistent session id across every per-session map;
 *  - trace `surface` back to the real Phase-2 expected-contract snapshot it cites
 *    (deep equality — this is the strongest "no invented section data" check).
 */

const here = dirname(fileURLToPath(import.meta.url))
const repoRoot = resolve(here, '..', '..')
const fixturesDir = join(repoRoot, 'webui-build', 'src', 'pharos-host', 'fixtures', 'phase3c')

const SECTION_NAMES = new Set([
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
const VISIBLE_CAPABILITIES = new Set(['supported', 'derived'])
const CAPABILITIES = new Set(['supported', 'derived', 'unsupported', 'unverified'])
const ENTRY_KINDS = new Set(['dir', 'file', 'symlink'])

const fixtureFiles = (await readdir(fixturesDir))
  .filter((name) => name.endsWith('.json'))
  .sort()

assert.ok(fixtureFiles.length >= 3, 'at least dsh/codex/cursor surface fixtures are committed')

const fixtures = []
for (const file of fixtureFiles) {
  const raw = await readFile(join(fixturesDir, file), 'utf8')
  fixtures.push({ file, fixture: JSON.parse(raw), raw })
}

const isRecord = (value) => typeof value === 'object' && value !== null && !Array.isArray(value)

/** Recursively assert every string survives a UTF-8 bytes round-trip. */
function assertUtf8(value, where) {
  if (typeof value === 'string') {
    const bytes = Buffer.from(value, 'utf8')
    assert.equal(bytes.toString('utf8'), value, `${where} is not valid UTF-8 text`)
    return
  }
  if (Array.isArray(value)) {
    value.forEach((item, index) => assertUtf8(item, `${where}[${index}]`))
    return
  }
  if (isRecord(value)) {
    for (const [key, item] of Object.entries(value)) assertUtf8(item, `${where}.${key}`)
  }
}

function assertSessions(mark, fixture) {
  const sessions = fixture.sessions
  assert.ok(Array.isArray(sessions) && sessions.length > 0, `${mark}: sessions must be a non-empty array`)
  const ids = new Set()
  for (const session of sessions) {
    assert.ok(isRecord(session), `${mark}: session entry must be an object`)
    assert.ok(typeof session.sessionId === 'string' && session.sessionId !== '', `${mark}: sessionId`)
    assert.equal(session.machineId, 'pharos', `${mark}: machineId`)
    assert.ok(typeof session.agentType === 'string' && session.agentType !== '', `${mark}: agentType`)
    assert.ok(typeof session.workspacePath === 'string' && isAbsolute(session.workspacePath), `${mark}: workspacePath must be absolute`)
    assert.ok(typeof session.status === 'string', `${mark}: status`)
    assert.ok(!ids.has(session.sessionId), `${mark}: duplicate sessionId ${session.sessionId}`)
    ids.add(session.sessionId)
  }
  return ids
}

function assertReplayShape(mark, fixture, sessionIds) {
  // 3b shape keys are still required so the existing panel/session transport works.
  for (const key of ['name', 'home', 'sessions', 'history', 'progress', 'config', 'interactions', 'events', 'provenance']) {
    assert.ok(key in fixture, `${mark}: missing 3b fixture key ${key}`)
  }
  // Phase-3c replay keys.
  for (const key of [
    'surface',
    'trees',
    'contents',
    'images',
    'commandOutputs',
    'terminalOutput',
    'surfaceEvents',
  ]) {
    assert.ok(isRecord(fixture[key]), `${mark}: missing Phase-3c replay key ${key}`)
  }
  for (const key of [
    'surface',
    'trees',
    'contents',
    'images',
    'commandOutputs',
    'terminalOutput',
    'surfaceEvents',
  ]) {
    const keys = Object.keys(fixture[key])
    assert.deepEqual(
      keys.filter((id) => !sessionIds.has(id)),
      [],
      `${mark}: ${key} keys must all be declared session ids`,
    )
  }
  // Per-session 3b tables use the same ids.
  for (const key of ['history', 'progress', 'config', 'interactions']) {
    assert.deepEqual(
      Object.keys(fixture[key]).filter((id) => !sessionIds.has(id)),
      [],
      `${mark}: ${key} keys must all be declared session ids`,
    )
  }
  assert.ok(isRecord(fixture.provenance), `${mark}: provenance object required`)
}

function assertCapabilityHonesty(mark, sessionId, surface) {
  assert.ok(isRecord(surface), `${mark}/${sessionId}: surface must be an object`)
  assert.equal(surface.schemaVersion, 1, `${mark}/${sessionId}: schemaVersion`)
  assert.equal(surface.sessionId, sessionId, `${mark}/${sessionId}: surface.sessionId must match its map key`)
  assert.ok(Number.isInteger(surface.revision) && surface.revision >= 0, `${mark}/${sessionId}: revision`)
  assert.ok(typeof surface.generatedAt === 'string' && surface.generatedAt !== '', `${mark}/${sessionId}: generatedAt`)
  assert.ok(typeof surface.adapterKind === 'string' && surface.adapterKind !== '', `${mark}/${sessionId}: adapterKind`)

  const capabilityBySection = new Map()
  assert.ok(Array.isArray(surface.capabilities) && surface.capabilities.length > 0, `${mark}/${sessionId}: capabilities`)
  for (const entry of surface.capabilities) {
    assert.ok(isRecord(entry), `${mark}/${sessionId}: capability entry must be an object`)
    assert.ok(SECTION_NAMES.has(entry.section), `${mark}/${sessionId}: unknown capability section ${entry.section}`)
    assert.ok(CAPABILITIES.has(entry.capability), `${mark}/${sessionId}: unknown capability ${entry.capability}`)
    assert.ok(typeof entry.source === 'string' && entry.source !== '', `${mark}/${sessionId}: capability source`)
    if (!VISIBLE_CAPABILITIES.has(entry.capability)) {
      assert.ok(
        typeof entry.reason === 'string' && entry.reason !== '',
        `${mark}/${sessionId}: ${entry.section} ${entry.capability} needs a real reason`,
      )
    }
    assert.ok(!capabilityBySection.has(entry.section), `${mark}/${sessionId}: duplicate capability for ${entry.section}`)
    capabilityBySection.set(entry.section, entry)
  }

  assert.ok(isRecord(surface.sections), `${mark}/${sessionId}: sections object`)
  for (const section of Object.keys(surface.sections)) {
    assert.ok(SECTION_NAMES.has(section), `${mark}/${sessionId}: unknown section payload ${section}`)
    const capability = capabilityBySection.get(section)
    assert.ok(capability, `${mark}/${sessionId}: section ${section} has a payload but no capability entry`)
    assert.ok(
      VISIBLE_CAPABILITIES.has(capability.capability),
      `${mark}/${sessionId}: section ${section} payload is not permitted by capability ${capability.capability}`,
    )
    const payload = surface.sections[section]
    assert.ok(payload !== null && payload !== undefined, `${mark}/${sessionId}: section ${section} payload is empty`)
    // A capability that is only "supported" must never carry a synthesized cost.
    if (section === 'cost') {
      assert.equal(payload.costSource, 'vendor', `${mark}/${sessionId}: cost must keep its real vendor source`)
      if ('totalUsd' in payload) {
        assert.ok(
          typeof payload.totalUsd === 'number' && Number.isFinite(payload.totalUsd),
          `${mark}/${sessionId}: cost.totalUsd must be the real vendor number`,
        )
        assert.ok(
          !('derived' in payload) && !('estimated' in payload),
          `${mark}/${sessionId}: cost.totalUsd must never be synthesized`,
        )
      }
    }
  }
}

/**
 * The cited Phase-2 contract snapshot is the authority for every vendor-provided
 * section/capability. The only allowed divergence is an explicitly documented
 * addition (a real host-derived section, e.g. `git`) plus its capability override,
 * recorded in `provenance.surfaceAdditions` / `provenance.capabilityOverrides`.
 * Everything else must be byte-identical: no invented vendor section data.
 */
async function assertSurfaceMatchesCitedSource(mark, fixture, sessionId) {
  const source = fixture.provenance?.surface
  assert.ok(typeof source === 'string' && source !== '', `${mark}: provenance.surface must cite the real contract snapshot`)
  const absolute = resolve(repoRoot, source)
  assert.ok(absolute.startsWith(repoRoot), `${mark}: provenance.surface must be inside the repo`)
  const expected = JSON.parse(await readFile(absolute, 'utf8'))
  const actual = fixture.surface[sessionId]
  const additions = new Set(Array.isArray(fixture.provenance?.surfaceAdditions) ? fixture.provenance.surfaceAdditions : [])
  const overrides = new Map(
    (Array.isArray(fixture.provenance?.capabilityOverrides) ? fixture.provenance.capabilityOverrides : []).map(
      (override) => [override.section, override],
    ),
  )

  for (const key of ['schemaVersion', 'sessionId', 'revision', 'generatedAt', 'adapterKind']) {
    assert.deepEqual(actual[key], expected[key], `${mark}: surface.${key} must be the real snapshot value`)
  }
  for (const [section, payload] of Object.entries(expected.sections)) {
    assert.deepEqual(
      actual.sections[section],
      payload,
      `${mark}: vendor section ${section} must be byte-identical to ${source} (no invented section data)`,
    )
  }
  const extraSections = Object.keys(actual.sections).filter((section) => !(section in expected.sections))
  assert.deepEqual(
    extraSections.filter((section) => !additions.has(section)),
    [],
    `${mark}: unexpected surface section(s) not in ${source}`,
  )
  assert.deepEqual(
    [...additions].filter((section) => !(section in actual.sections)),
    [],
    `${mark}: documented surface addition is missing from the payload`,
  )
  assert.deepEqual(
    actual.capabilities.map((entry) => entry.section),
    expected.capabilities.map((entry) => entry.section),
    `${mark}: capability section list must be the real snapshot list`,
  )
  for (const expectedEntry of expected.capabilities) {
    const actualEntry = actual.capabilities.find((entry) => entry.section === expectedEntry.section)
    assert.ok(actualEntry, `${mark}: missing capability ${expectedEntry.section}`)
    const override = overrides.get(expectedEntry.section)
    if (override === undefined) {
      assert.deepEqual(actualEntry, expectedEntry, `${mark}: capability ${expectedEntry.section} must be the real snapshot value`)
      continue
    }
    assert.equal(override.from, expectedEntry.capability, `${mark}: capability override must record the real snapshot capability`)
    assert.equal(actualEntry.capability, override.to, `${mark}: capability override target`)
    assert.ok(typeof override.reason === 'string' && override.reason !== '', `${mark}: capability override reason`)
    assert.equal(actualEntry.capability, 'derived', `${mark}: host-derived sections must be badged derived`)
    assert.ok(typeof actualEntry.reason === 'string' && actualEntry.reason !== '', `${mark}: derived capability needs a reason`)
  }
  assert.deepEqual(
    [...overrides.keys()].filter((section) => expected.capabilities.every((entry) => entry.section !== section)),
    [],
    `${mark}: capability override for a section not in the real snapshot`,
  )
}


function assertArtifacts(mark, sessionId, fixture) {
  const surface = fixture.surface[sessionId]
  const artifacts = surface.sections.artifacts?.items
  const contents = fixture.contents[sessionId]
  if (artifacts === undefined) {
    assert.deepEqual(contents, {}, `${mark}/${sessionId}: contents without an artifacts section`)
    return
  }
  assert.ok(Array.isArray(artifacts), `${mark}/${sessionId}: artifacts.items array`)
  const ids = new Set()
  for (const artifact of artifacts) {
    assert.ok(isRecord(artifact), `${mark}/${sessionId}: artifact must be an object`)
    assert.ok(typeof artifact.id === 'string' && artifact.id !== '', `${mark}/${sessionId}: artifact id`)
    assert.ok(typeof artifact.path === 'string' && isAbsolute(artifact.path), `${mark}/${sessionId}: artifact absolute path`)
    assert.ok(typeof artifact.change === 'string' && artifact.change !== '', `${mark}/${sessionId}: artifact change`)
    assert.equal(typeof artifact.hasDiff, 'boolean', `${mark}/${sessionId}: artifact hasDiff`)
    assert.ok(!ids.has(artifact.id), `${mark}/${sessionId}: duplicate artifact id ${artifact.id}`)
    ids.add(artifact.id)

    const entry = contents[artifact.id]
    if (artifact.hasDiff === true) {
      assert.ok(isRecord(entry), `${mark}/${sessionId}: hasDiff artifact ${artifact.id} has no contents entry`)
      assert.ok(
        typeof entry.diff === 'string' && entry.diff.trim() !== '',
        `${mark}/${sessionId}: hasDiff artifact ${artifact.id} must carry its real diff`,
      )
    }
    if (entry !== undefined) {
      assert.ok(isRecord(entry), `${mark}/${sessionId}: content entry for ${artifact.id} must be an object`)
      const content = entry.content
      const hasContent = isRecord(content) && (typeof content.text === 'string' || typeof content.base64 === 'string')
      assert.ok(
        hasContent || (typeof entry.diff === 'string' && entry.diff.trim() !== ''),
        `${mark}/${sessionId}: artifact ${artifact.id} content is empty`,
      )
      if (isRecord(content)) {
        if (typeof content.text === 'string') assert.ok(content.text !== '', `${mark}/${sessionId}: empty artifact text ${artifact.id}`)
        if (typeof content.base64 === 'string') assert.ok(content.base64 !== '', `${mark}/${sessionId}: empty artifact base64 ${artifact.id}`)
        assert.ok(
          typeof content.contentType === 'string' && content.contentType !== '',
          `${mark}/${sessionId}: artifact contentType for ${artifact.id}`,
        )
      }
    } else {
      assert.fail(`${mark}/${sessionId}: artifact ${artifact.id} has neither content nor diff (fake/empty artifact)`)
    }
  }
  for (const id of Object.keys(contents)) {
    assert.ok(ids.has(id), `${mark}/${sessionId}: content entry ${id} is not a real artifact`)
  }
}

function assertTrees(mark, sessionId, fixture) {
  const trees = fixture.trees[sessionId]
  assert.ok(isRecord(trees), `${mark}/${sessionId}: trees object`)
  assert.ok(Object.keys(trees).length > 0, `${mark}/${sessionId}: at least the workspace root must be listed`)
  for (const [dir, page] of Object.entries(trees)) {
    assert.ok(isAbsolute(dir), `${mark}/${sessionId}: tree map key must be an absolute dir (${dir})`)
    assert.ok(isRecord(page), `${mark}/${sessionId}: tree page for ${dir}`)
    assert.equal(page.path, dir, `${mark}/${sessionId}: tree page path must equal its map key`)
    assert.ok(Array.isArray(page.entries), `${mark}/${sessionId}: tree entries for ${dir}`)
    assert.equal(typeof page.truncated, 'boolean', `${mark}/${sessionId}: tree truncated for ${dir}`)
    const names = new Set()
    for (const entry of page.entries) {
      assert.ok(isRecord(entry), `${mark}/${sessionId}: tree entry for ${dir}`)
      assert.ok(typeof entry.name === 'string' && entry.name !== '' && entry.name !== '.' && entry.name !== '..', `${mark}/${sessionId}: real tree entry name`)
      assert.ok(ENTRY_KINDS.has(entry.kind), `${mark}/${sessionId}: tree entry kind ${entry.kind}`)
      assert.equal(entry.path, join(dir, entry.name), `${mark}/${sessionId}: tree entry path for ${entry.name}`)
      if (entry.kind === 'file' || entry.kind === 'symlink') {
        assert.ok(Number.isInteger(entry.size) && entry.size >= 0, `${mark}/${sessionId}: tree file size for ${entry.name}`)
      }
      assert.ok(!names.has(entry.name), `${mark}/${sessionId}: duplicate tree entry ${entry.name}`)
      names.add(entry.name)
    }
  }
  const cwd = fixture.surface[sessionId].sections.projectTree?.cwd
  if (typeof cwd === 'string') {
    assert.ok(trees[cwd], `${mark}/${sessionId}: root tree page must cover the real projectTree cwd ${cwd}`)
  }
}

function assertCommandData(mark, sessionId, fixture) {
  const surface = fixture.surface[sessionId]
  const recent = surface.sections.terminal?.recentCommands ?? []
  const commandIds = new Set(recent.map((command) => command.id))
  const commandOutputs = fixture.commandOutputs[sessionId]
  const terminalOutput = fixture.terminalOutput[sessionId]
  assert.ok(isRecord(commandOutputs), `${mark}/${sessionId}: commandOutputs object`)
  assert.ok(isRecord(terminalOutput), `${mark}/${sessionId}: terminalOutput object`)
  for (const [commandId, page] of Object.entries(commandOutputs)) {
    assert.ok(isRecord(page), `${mark}/${sessionId}: command output page ${commandId}`)
    assert.equal(page.commandId, commandId, `${mark}/${sessionId}: command output page id`)
    assert.ok(Number.isInteger(page.offset) && page.offset >= 0, `${mark}/${sessionId}: command offset ${commandId}`)
    assert.ok(Number.isInteger(page.limit) && page.limit >= 0, `${mark}/${sessionId}: command limit ${commandId}`)
    assert.ok(Number.isInteger(page.totalBytes) && page.totalBytes >= 0, `${mark}/${sessionId}: command totalBytes ${commandId}`)
    assert.equal(typeof page.content, 'string', `${mark}/${sessionId}: command content ${commandId}`)
    assert.equal(typeof page.truncated, 'boolean', `${mark}/${sessionId}: command truncated ${commandId}`)
    assert.equal(
      page.returnedBytes,
      Buffer.byteLength(page.content, 'utf8'),
      `${mark}/${sessionId}: command returnedBytes must equal the real UTF-8 bytes (${commandId})`,
    )
    if (page.offset === 0 && page.truncated === false && page.evicted === false) {
      assert.equal(
        page.totalBytes,
        Buffer.byteLength(page.content, 'utf8'),
        `${mark}/${sessionId}: untruncated command totalBytes must match its real content (${commandId})`,
      )
    }
    assert.ok(page.totalBytes >= page.returnedBytes, `${mark}/${sessionId}: command totalBytes >= returnedBytes (${commandId})`)
  }
  for (const [streamId, text] of Object.entries(terminalOutput)) {
    assert.ok(typeof text === 'string', `${mark}/${sessionId}: terminalOutput[${streamId}] must be UTF-8 text`)
    assert.ok(text !== '', `${mark}/${sessionId}: terminalOutput[${streamId}] must not be invented empty text`)
    const bytes = Buffer.from(text, 'utf8')
    assert.equal(bytes.toString('utf8'), text, `${mark}/${sessionId}: terminalOutput[${streamId}] is not valid UTF-8`)
  }
  for (const commandId of commandIds) {
    assert.ok(terminalOutput[commandId] !== undefined, `${mark}/${sessionId}: retained command ${commandId} has no real terminal bytes`)
  }
  assert.deepEqual(
    Object.keys(terminalOutput).filter((id) => !commandIds.has(id)),
    [],
    `${mark}/${sessionId}: terminalOutput streams must be real retained commands`,
  )
}

function assertImagesAndEvents(mark, sessionId, fixture) {
  for (const [imageId, image] of Object.entries(fixture.images[sessionId])) {
    assert.ok(isRecord(image), `${mark}/${sessionId}: image ${imageId}`)
    assert.ok(typeof image.base64 === 'string' && image.base64 !== '', `${mark}/${sessionId}: image bytes ${imageId}`)
    assert.ok(typeof image.contentType === 'string' && image.contentType !== '', `${mark}/${sessionId}: image contentType ${imageId}`)
  }
  const events = fixture.surfaceEvents[sessionId]
  assert.ok(Array.isArray(events), `${mark}/${sessionId}: surfaceEvents must be an array`)
  for (const frame of events) {
    assert.ok(isRecord(frame), `${mark}/${sessionId}: surface event frame must be an object`)
    assert.ok(typeof frame.type === 'string' && frame.type !== '', `${mark}/${sessionId}: surface event frame type`)
  }
}

for (const { file, fixture, raw } of fixtures) {
  const mark = file.replace(/\.json$/, '')

  test(`${mark}: valid JSON, self-consistent session ids, Phase-3c replay keys`, () => {
    assert.ok(raw.trim().startsWith('{'), `${mark}: must be a JSON object`)
    const sessionIds = assertSessions(mark, fixture)
    assertReplayShape(mark, fixture, sessionIds)
  })

  test(`${mark}: surface capabilities are honest and cite the real contract snapshot`, async () => {
    const sessionIds = assertSessions(mark, fixture)
    for (const sessionId of sessionIds) {
      assertCapabilityHonesty(mark, sessionId, fixture.surface[sessionId])
      await assertSurfaceMatchesCitedSource(mark, fixture, sessionId)
    }
  })

  test(`${mark}: artifacts are real (no invented content, hasDiff backed by a diff)`, () => {
    for (const sessionId of assertSessions(mark, fixture)) assertArtifacts(mark, sessionId, fixture)
  })

  test(`${mark}: tree pages are real directory listings keyed by their absolute path`, () => {
    for (const sessionId of assertSessions(mark, fixture)) assertTrees(mark, sessionId, fixture)
  })

  test(`${mark}: command/terminal output is the real captured UTF-8 text`, () => {
    for (const sessionId of assertSessions(mark, fixture)) assertCommandData(mark, sessionId, fixture)
  })

  test(`${mark}: image/surface-stream replay data is present only when real`, () => {
    for (const sessionId of assertSessions(mark, fixture)) assertImagesAndEvents(mark, sessionId, fixture)
    assertUtf8(fixture, mark)
  })
}

test('phase3c git payloads are the real Phase-2 host probe (derived, no invented fields)', () => {
  let payloads = 0
  for (const { file, fixture } of fixtures) {
    const mark = file.replace(/\.json$/, '')
    for (const sessionId of assertSessions(mark, fixture)) {
      const surface = fixture.surface[sessionId]
      const git = surface.sections.git
      if (git === undefined) continue
      payloads += 1
      const probe = fixture.provenance?.git
      assert.ok(isRecord(probe), `${mark}: a git payload requires the real probe record in provenance.git`)
      assert.equal(probe.exitCode, 0, `${mark}: the recorded git probe must have succeeded`)
      assert.match(probe.command, /git -C .+ status --porcelain=v2 --branch$/, `${mark}: real probe command`)
      assert.equal(typeof probe.stdout, 'string', `${mark}: probe stdout must be recorded verbatim`)
      assert.equal(probe.workspace, fixture.sessions[0].workspacePath, `${mark}: the probe ran in the session workspace`)
      assert.equal(git.isRepo, true, `${mark}: isRepo from the probe`)
      assert.equal(git.worktree, probe.workspace, `${mark}: worktree is the real probed root`)
      assert.equal(git.derivedFrom, `git status in ${probe.workspace}`, `${mark}: derived badge (Phase-2 host probe)`)

      const stdout = probe.stdout
      const readHeader = (name) => {
        const match = stdout.match(new RegExp(`^# ${name} (.+)$`, 'm'))
        return match === null ? undefined : match[1].trim()
      }
      const branch = readHeader('branch\\.head')
      if (branch === undefined || branch.startsWith('(')) {
        assert.ok(!('branch' in git), `${mark}: no branch unless the probe reports a real branch name`)
      } else {
        assert.equal(git.branch, branch, `${mark}: branch must equal the real probe value`)
      }
      const upstream = readHeader('branch\\.upstream')
      if (upstream === undefined || upstream === '') {
        assert.ok(!('upstream' in git), `${mark}: no invented upstream`)
      } else {
        assert.equal(git.upstream, upstream, `${mark}: upstream from the probe`)
      }
      if (readHeader('branch\\.ab') === undefined) {
        assert.ok(!('ahead' in git), `${mark}: no invented ahead count`)
        assert.ok(!('behind' in git), `${mark}: no invented behind count`)
      }
      const lines = stdout.split('\n')
      const tracked = lines.filter((line) => /^[12u] /.test(line))
      const staged = tracked.filter((line) => {
        const xy = line.split(/\s+/)[1] ?? ''
        return xy.length > 0 && xy[0] !== '.'
      }).length
      const untracked = lines.filter((line) => line.startsWith('? ')).length
      assert.equal(git.changed, tracked.length, `${mark}: changed counts only real tracked porcelain entries`)
      assert.equal(git.staged, staged, `${mark}: staged counts only real index-status porcelain entries`)
      assert.equal(git.untracked, untracked, `${mark}: untracked counts only real "? " porcelain entries`)
      const trimmed = stdout.replace(/\n+$/, '')
      if (trimmed === '') assert.ok(!('statusPorcelain' in git), `${mark}: empty porcelain stays absent`)
      else assert.equal(git.statusPorcelain, trimmed, `${mark}: statusPorcelain is the real probe stdout`)
      assert.ok(Number.isInteger(git.revision) && git.revision >= 0, `${mark}: git revision`)
      assert.ok(typeof git.updatedAt === 'string' && git.updatedAt !== '', `${mark}: git updatedAt`)

      const capability = surface.capabilities.find((entry) => entry.section === 'git')
      assert.equal(capability.capability, 'derived', `${mark}: host-derived git capability must be derived`)
      assert.ok(typeof capability.reason === 'string' && capability.reason !== '', `${mark}: derived git reason`)
    }
  }
  assert.ok(payloads >= 2, 'dsh-surface and codex-surface must carry the real host-derived git section')
})

test('phase3c fixtures cover the capability contrast (dsh vs codex vs cursor)', () => {
  const byName = new Map(fixtures.map(({ file, fixture }) => [file.replace(/\.json$/, ''), fixture]))
  const visible = (fixture, section) => {
    const surface = fixture.surface[Object.keys(fixture.surface)[0]]
    const entry = surface.capabilities.find((capability) => capability.section === section)
    return entry !== undefined && VISIBLE_CAPABILITIES.has(entry.capability) && surface.sections[section] !== undefined
  }
  const dsh = byName.get('dsh-surface')
  const codex = byName.get('codex-surface')
  const cursor = byName.get('cursor-surface')
  assert.ok(dsh && codex && cursor, 'dsh-surface, codex-surface and cursor-surface must all be committed')
  assert.ok(visible(dsh, 'todos'), 'dsh-surface must carry the real captured todos section')
  assert.ok(visible(dsh, 'plan'), 'dsh-surface must carry the real captured plan section')
  assert.ok(!visible(codex, 'documents'), 'codex must not advertise documents')
  assert.ok(!visible(codex, 'preview'), 'codex must not advertise preview')
  assert.ok(!visible(cursor, 'git'), 'cursor must not advertise git')
  assert.ok(!visible(cursor, 'goal'), 'cursor must not advertise goal')
  assert.ok(visible(cursor, 'terminal') && visible(cursor, 'artifacts'), 'cursor still has terminal/artifacts')
})
