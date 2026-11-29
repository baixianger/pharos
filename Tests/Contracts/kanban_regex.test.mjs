import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
const doc = JSON.parse(await readFile(new URL('../../contracts/openapi/current.json', import.meta.url)));
const cases = JSON.parse(await readFile(process.env.PHAROS_KANBAN_BOUNDARY_SAMPLES));
const props = doc.components.schemas.CreateChannelKanbanCardRequest.properties;
test('ECMAScript patterns match real Rust trim boundaries', () => {
  assert.ok(cases.length >= 60);
  for (const item of cases) {
    const title = typeof item.body.title === 'string' && new RegExp(props.title.pattern).test(item.body.title);
    const status = item.body.status == null || new RegExp(props.status.pattern).test(item.body.status);
    assert.equal(title && status, item.accepted, `${item.kind} ${item.codepoint ?? item.body.status}`);
  }
});
