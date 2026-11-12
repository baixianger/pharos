import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

const webui = name => new URL(`../../webui/${name}`, import.meta.url);
const canvas = name => new URL(`../../Sources/Pharos/Resources/WebCanvas/${name}`, import.meta.url);

const css = await readFile(canvas('dsh-stream.css'), 'utf8');

const ROOT = '#grok-ui-mockup .gb-chat.dsh-session-pane';

// Tiny CSS contract helpers. The stylesheet is plain CSS with nested @media /
// @supports blocks: strip comments, then collect the leaf declaration blocks
// only. An at-rule prelude can never match the pattern because its body
// contains nested blocks, so every collected block is a real style rule.
function declarationBlocks(stylesheet) {
  const stripped = stylesheet.replace(/\/\*[\s\S]*?\*\//g, '');
  const blocks = [];
  const pattern = /([^{}]+)\{([^{}]*)\}/g;
  let match;
  while ((match = pattern.exec(stripped)) !== null) {
    blocks.push({
      selector: match[1].replace(/\s+/g, ' ').trim(),
      body: match[2]
    });
  }
  return blocks;
}

function declarations(body) {
  const result = new Map();
  for (const chunk of body.split(';')) {
    const colon = chunk.indexOf(':');
    if (colon === -1) continue;
    const property = chunk.slice(0, colon).trim().toLowerCase();
    const value = chunk.slice(colon + 1).trim().replace(/\s+/g, ' ');
    if (property) result.set(property, value);
  }
  return result;
}

// The rule is asserted on its exact selector (not a substring) so the docked
// rule and its `.is-hero` override cannot be confused for one another.
function declarationsFor(selector) {
  const matches = declarationBlocks(css).filter(block => block.selector === selector);
  assert.equal(matches.length, 1, `expected exactly one declaration block for ${selector}`);
  return declarations(matches[0].body);
}

// Split a shorthand value on top-level whitespace (var(...) stays one token).
function tokens(value) {
  const parts = [];
  let depth = 0;
  let current = '';
  for (const char of value) {
    if (char === '(') depth += 1;
    if (char === ')') depth -= 1;
    if (depth === 0 && /\s/.test(char)) {
      if (current) parts.push(current);
      current = '';
    } else {
      current += char;
    }
  }
  if (current) parts.push(current);
  return parts;
}

// Resolve the effective bottom padding from either the longhand or the
// `padding: top sides bottom` shorthand the stylesheet actually uses.
function bottomPadding(decls) {
  if (decls.has('padding-bottom')) return decls.get('padding-bottom');
  const shorthand = decls.get('padding');
  if (!shorthand) return null;
  const parts = tokens(shorthand);
  if (parts.length === 1) return parts[0];
  if (parts.length === 2) return parts[1];
  return parts[2] ?? null;
}

test('docked composer wrap keeps the real dsh 8px bottom pad (figma Input_Bottom B8)', () => {
  const selector = `${ROOT} .gb-composer-wrap`;
  assert.ok(!selector.includes('.is-hero'), 'the default wrap rule is the docked seat');
  const docked = declarationsFor(selector);

  // 4px is real dsh's StatsPills exception. Pharos has no stats row, so the
  // docked default must be the drawn B8 under the input card.
  assert.equal(bottomPadding(docked), '8px', 'docked wrap pads 8px beneath the input card');

  const shorthand = docked.get('padding');
  assert.ok(shorthand, 'docked wrap keeps the side-clearance shorthand');
  const parts = tokens(shorthand);
  assert.equal(parts[0], '0', 'the wrap itself has no top pad');
  assert.equal(parts[1], 'var(--dsh-composer-side-clearance)', 'side clearance is unchanged');
  assert.equal(parts[2], '8px', 'bottom is the B8 pad, not the StatsPills 4px');
});

test('hero composer wrap keeps no bottom pad and the 32px seat inset', () => {
  const heroWrap = declarationsFor(`${ROOT}.is-hero .gb-composer-wrap`);
  assert.equal(bottomPadding(heroWrap), '0', 'hero wrap still adds no bottom pad');

  const heroSeat = declarationsFor(`${ROOT}.is-hero .dsh-composer-seat`);
  assert.equal(bottomPadding(heroSeat), '32px', 'the centered hero seat keeps its 32px inset');
});

test('webui and packaged dsh-stream.css stay byte-identical (asset_sync)', async () => {
  const webuiCss = await readFile(webui('dsh-stream.css'));
  const packagedCss = await readFile(canvas('dsh-stream.css'));
  assert.ok(
    webuiCss.equals(packagedCss),
    'dsh-stream.css must be identical in webui/ and Sources/.../WebCanvas/'
  );
});
