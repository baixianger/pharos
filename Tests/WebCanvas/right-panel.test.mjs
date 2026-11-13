import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

import {
  AUTO_OPEN_EXTRAS,
  AUTO_OPEN_PRIMARY,
  MAX_AUTO_EXTRAS,
  TAB_DEFINITIONS,
  TAB_SECTION,
  autoOpenPlan,
  capabilityVisible,
  fallbackTabs,
  hiddenSections,
  rightPanelDisabled,
  rightPanelStateAttribute,
  sectionCapability,
  sectionHasData,
  sectionsContract,
  shownSections,
  shownTabNames,
} from '../../webui-build/src/pharos-host/pharos-right-panel.js';
import { rightPanelTabs, visibleSections } from '../../webui-build/src/pharos-host/map-surface.js';

const fixture = name =>
  new URL(`../../rust/crates/pharos-session/tests/fixtures/surface/${name}.expected.json`, import.meta.url);

async function loadSurface(name) {
  return JSON.parse(await readFile(fixture(name), 'utf8'));
}

const dsh = await loadSurface('dsh-fd9a461c');
const dshSecond = await loadSurface('dsh-02949117');
const codex = await loadSurface('codex-app-server-2');
const cursor = await loadSurface('cursor-acp');
const claude = await loadSurface('claude-init');

const ALL_FIXTURES = { dsh, dshSecond, codex, cursor, claude };

const kindsOf = tabs => tabs.map(tab => tab.kind);

/** Every tab the plan lists must be backed by a supported/derived section with real data. */
function assertPlanIsHonest(surface) {
  const capabilities = new Map((surface.capabilities ?? []).map(entry => [entry.section, entry.capability]));
  const visible = new Set(visibleSections(surface));
  for (const tab of rightPanelTabs(surface)) {
    const section = TAB_SECTION[tab.kind];
    assert.ok(section, `tab kind ${tab.kind} maps to a surface section`);
    assert.ok(
      capabilities.get(section) === 'supported' || capabilities.get(section) === 'derived',
      `${tab.kind} must only exist for a supported/derived capability`
    );
    assert.ok(visible.has(section), `${tab.kind} must only exist for a visible section`);
    assert.ok(sectionHasData(surface.sections[section], section), `${tab.kind} must carry real data`);
  }
}

test('capability gate: a provider without git never gets a Git tab', () => {
  // cursor-acp declares git unsupported; no fixture payload either.
  assert.ok(!kindsOf(rightPanelTabs(cursor)).includes('pharos:git'));
  // codex declares git supported but the capture carries no vendor git payload:
  // a supported capability without data must stay hidden.
  assert.ok(!kindsOf(rightPanelTabs(codex)).includes('pharos:git'));
  // dsh does not put a git payload in this capture either.
  assert.ok(!kindsOf(rightPanelTabs(dsh)).includes('pharos:git'));
});

test('capability gate: a provider without todos/preview never gets those tabs', () => {
  // codex: todos unverified, preview unsupported, documents unsupported.
  assert.ok(!kindsOf(rightPanelTabs(codex)).includes('pharos:todos'));
  assert.ok(!kindsOf(rightPanelTabs(codex)).includes('pharos:preview'));
  // claude: preview unsupported.
  assert.ok(!kindsOf(rightPanelTabs(claude)).includes('pharos:preview'));
  // cursor: goal/preview/documents unsupported.
  assert.ok(!kindsOf(rightPanelTabs(cursor)).includes('pharos:goal'));
  assert.ok(!kindsOf(rightPanelTabs(cursor)).includes('pharos:preview'));
});

test('capability gate: dsh shows its real plan/todos/usage/model/status surfaces', () => {
  const kinds = kindsOf(rightPanelTabs(dsh));
  for (const kind of ['terminal', 'files', 'pharos:artifacts', 'pharos:plan', 'pharos:todos', 'pharos:usage', 'pharos:model', 'pharos:status']) {
    assert.ok(kinds.includes(kind), `dsh plan should include ${kind}`);
  }
  // No payloads for these in the dsh capture -> no invented tabs.
  for (const kind of ['pharos:cost', 'pharos:goal', 'pharos:mcp', 'pharos:subagents', 'pharos:images', 'pharos:preview']) {
    assert.ok(!kinds.includes(kind), `dsh plan must not invent ${kind}`);
  }
});

test('capability gate: codex real cost/quota shows, but USD is never synthesized', () => {
  const kinds = kindsOf(rightPanelTabs(codex));
  assert.ok(kinds.includes('pharos:cost'));
  assert.ok(kinds.includes('pharos:usage'));
  assert.ok(kinds.includes('pharos:mcp'));
  const cost = codex.sections.cost;
  assert.equal(cost.totalUsd, undefined, 'codex has no vendor USD field');
  assert.ok(typeof cost.creditsBalance === 'string', 'the vendor credit string is real cost data');
});

test('every plan tab in every real fixture is capability-visible with real data', () => {
  for (const [name, surface] of Object.entries(ALL_FIXTURES)) {
    assertPlanIsHonest(surface);
    for (const kind of kindsOf(rightPanelTabs(surface))) {
      assert.ok(
        TAB_DEFINITIONS.some(definition => definition.kind === kind) || kind === 'terminal' || kind === 'files',
        `${name}: ${kind} is a registered tab kind`
      );
    }
  }
});

test('hidden sections are those without capability/payload and never appear as tabs', () => {
  const cases = [
    [cursor, ['git', 'goal', 'preview', 'documents']],
    [codex, ['todos', 'preview', 'documents']],
    [claude, ['preview', 'terminal', 'artifacts']],
  ];
  for (const [surface, hidden] of cases) {
    const kinds = kindsOf(rightPanelTabs(surface));
    for (const section of hidden) {
      assert.ok(!kinds.includes(TAB_SECTION[section]), `hidden ${section} must not have a tab`);
      assert.ok(!capabilityVisible(surface, section) || !sectionHasData(surface.sections?.[section], section),
        `${section} is hidden for a real reason`);
    }
  }
});

test('pure fallback plan mirrors the canonical map-surface plan on real fixtures', () => {
  for (const [name, surface] of Object.entries(ALL_FIXTURES)) {
    assert.deepEqual(kindsOf(fallbackTabs(surface)), kindsOf(rightPanelTabs(surface)), `${name}: fallback plan kinds`);
  }
});

test('auto-open priority: terminal > files > git > artifacts > rest, regardless of input order', () => {
  const shuffled = [
    { kind: 'pharos:status' },
    { kind: 'pharos:artifacts' },
    { kind: 'pharos:git' },
    { kind: 'files' },
    { kind: 'terminal' },
    { kind: 'pharos:model' },
  ];
  assert.deepEqual(autoOpenPlan(shuffled), ['terminal', 'files', 'pharos:git', 'pharos:artifacts', 'pharos:model', 'pharos:status']);
});

test('auto-open extras are capped and follow the R2.5 "everything else" order', () => {
  const all = [...AUTO_OPEN_PRIMARY, ...AUTO_OPEN_EXTRAS].map(kind => ({ kind }));
  const plan = autoOpenPlan(all);
  assert.deepEqual(plan.slice(0, 4), AUTO_OPEN_PRIMARY);
  assert.deepEqual(plan.slice(4), AUTO_OPEN_EXTRAS.slice(0, MAX_AUTO_EXTRAS));
  assert.equal(plan.length, 4 + MAX_AUTO_EXTRAS);
  assert.deepEqual(autoOpenPlan(all, { maxExtras: 0 }), AUTO_OPEN_PRIMARY);
  assert.deepEqual(autoOpenPlan(all, { maxExtras: 3 }).slice(4), AUTO_OPEN_EXTRAS.slice(0, 3));
});

test('auto-open never lists a hidden/empty section and is empty without data', () => {
  // Real provider plan: cursor has no git/goal/preview tab to open.
  assert.deepEqual(autoOpenPlan(rightPanelTabs(cursor)), ['terminal', 'files', 'pharos:artifacts', 'pharos:model', 'pharos:status']);
  // No data -> nothing to open -> panel stays collapsed.
  assert.deepEqual(autoOpenPlan([]), []);
  assert.deepEqual(autoOpenPlan(rightPanelTabs({ capabilities: [], sections: {} })), []);
  assert.deepEqual(autoOpenPlan(rightPanelTabs(dshSecond)).includes('pharos:todos'), false);
});

test('?pharos-right-panel=closed disables auto-open but keeps the plan/evidence computable', () => {
  assert.deepEqual(autoOpenPlan(rightPanelTabs(dsh), { disabled: true }), []);
  assert.ok(rightPanelDisabled('?pharos-right-panel=closed'));
  assert.ok(rightPanelDisabled('pharos-right-panel=closed'));
  assert.ok(!rightPanelDisabled('?theme=dark&pharos-right-panel=open'));
  assert.ok(!rightPanelDisabled(''));
  assert.ok(!rightPanelDisabled('?theme=light'));
  assert.ok(sectionsContract(rightPanelTabs(dsh)).startsWith('shown:'));
});

test('DOM contract string: shown sections only, hidden sections named honestly', () => {
  const contract = sectionsContract(rightPanelTabs(codex));
  assert.match(contract, /^shown:[^;]+;hidden:[^;]*$/);
  const [shownPart, hiddenPart] = contract.split(';');
  const shown = shownPart.slice('shown:'.length).split(',').filter(Boolean);
  const hidden = hiddenPart.slice('hidden:'.length).split(',').filter(Boolean);
  assert.deepEqual(shown, shownTabNames(rightPanelTabs(codex)));
  assert.deepEqual(hidden, hiddenSections(rightPanelTabs(codex)));
  for (const section of ['git', 'todos', 'preview']) {
    assert.ok(!shown.includes(section), `${section} is not shown for codex`);
  }
  assert.ok(hidden.includes('git') && hidden.includes('todos') && hidden.includes('preview'));
  assert.ok(!hidden.includes('chrome'), 'chrome is shell state, not a right-panel section');
  assert.equal(sectionsContract([]), `shown:;hidden:${hiddenSections([]).join(',')}`);
});

test('DOM contract marks only sections with data as shown', () => {
  const contract = sectionsContract(rightPanelTabs(dsh));
  assert.match(contract, /^shown:terminal,files,artifacts,plan,todos,usage,model,status;/);
  for (const section of ['git', 'cost', 'goal', 'images', 'preview']) {
    assert.ok(!contract.split(';')[0].includes(section), `${section} hidden for dsh`);
  }
});

test('right-panel DOM attribute reflects the stock expansion state', () => {
  assert.equal(rightPanelStateAttribute(true), 'open');
  assert.equal(rightPanelStateAttribute(false), 'closed');
  assert.equal(rightPanelStateAttribute(undefined), 'closed');
});

test('registered tab kinds are unique and cover exactly the DESIGN-3C extension set', () => {
  const kinds = TAB_DEFINITIONS.map(definition => definition.kind);
  assert.equal(new Set(kinds).size, kinds.length, 'tab kinds are unique');
  assert.equal(kinds.length, 13);
  for (const kind of [
    'pharos:git',
    'pharos:artifacts',
    'pharos:plan',
    'pharos:todos',
    'pharos:goal',
    'pharos:usage',
    'pharos:cost',
    'pharos:model',
    'pharos:mcp',
    'pharos:subagents',
    'pharos:status',
    'pharos:images',
    'pharos:preview',
  ]) {
    assert.ok(kinds.includes(kind), `missing extension kind ${kind}`);
  }
  // Section mappings are the surface contract names.
  assert.equal(TAB_SECTION['pharos:usage'], 'contextUsage');
  assert.equal(TAB_SECTION['pharos:mcp'], 'mcpServers');
  assert.equal(TAB_SECTION['pharos:status'], 'sessionStatus');
  assert.equal(TAB_SECTION.files, 'projectTree');
});

test('capability vocabulary: only supported/derived may be visible', () => {
  assert.ok(capabilityVisible({ capabilities: [{ section: 'git', capability: 'derived' }] }, 'git'));
  assert.ok(capabilityVisible({ capabilities: [{ section: 'git', capability: 'supported' }] }, 'git'));
  assert.ok(!capabilityVisible({ capabilities: [{ section: 'git', capability: 'unsupported' }] }, 'git'));
  assert.ok(!capabilityVisible({ capabilities: [{ section: 'git', capability: 'unverified' }] }, 'git'));
  assert.ok(!capabilityVisible({ capabilities: [] }, 'git'), 'a missing capability entry is not visible');
  assert.equal(sectionCapability(codex, 'todos'), 'unverified');
});
