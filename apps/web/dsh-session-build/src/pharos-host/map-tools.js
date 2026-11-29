/**
 * Provider tool name → dsh `tool.call.toolview` key (REPORT §15.3).
 *
 * The vendored dsh client ships 58 keyed per-tool renderers plus a generic
 * fallback. dsh's own tools already use the keyed names; the Codex and Cursor
 * ACP adapters expose their own vendor names, which are normalised here to the
 * closest dsh view. Names this table does not know (including every
 * `mcp__<server>__<tool>`) fall through to the generic view exactly like dsh's
 * own dispatcher does — never invented into a richer card.
 *
 * The argument shapes stay provider-native: a codex `commandExecution` is
 * rendered by the dsh bash card only when its arguments can be expressed in the
 * dsh bash tool's own argument vocabulary (see `normalizeToolInput`).
 */

/** No keyed dsh view: the stock `GenericToolCard` owns the body. */
export const GENERIC_TOOL_VIEW = 'generic'

/** Exact dsh tool names that already have a keyed view. */
const DSH_KEYS = new Set([
  'bash',
  'read',
  'read_image',
  'write',
  'edit',
  'apply_patch',
  'grep',
  'glob',
  'todo_write',
  'web_search',
  'web_fetch',
  'ask_user_question',
])

/**
 * Vendor-name aliases (codex app-server item types / cursor ACP tool kinds).
 * Only tools with a faithful argument mapping are listed; anything else is
 * generic on purpose.
 */
const VENDOR_ALIASES = new Map([
  ['command_execution', 'bash'],
  ['commandexecution', 'bash'],
  ['execute', 'bash'],
  ['terminal', 'bash'],
  ['shell', 'bash'],
  ['read_file', 'read'],
  ['read_file_content', 'read'],
  ['file_change', 'apply_patch'],
  ['filechange', 'apply_patch'],
  ['applypatch', 'apply_patch'],
  ['str_replace', 'edit'],
  ['str_replace_editor', 'edit'],
  ['search_files', 'grep'],
  ['grep_search', 'grep'],
  ['find_files', 'glob'],
  ['todo_write', 'todo_write'],
])

/** Normalised tool name used for view selection. */
export function toolViewKey(name) {
  if (typeof name !== 'string' || name === '') return GENERIC_TOOL_VIEW
  if (DSH_KEYS.has(name)) return name
  const alias = VENDOR_ALIASES.get(name.toLowerCase())
  return alias ?? GENERIC_TOOL_VIEW
}

/**
 * Rewrite a provider-native argument object into the dsh tool vocabulary when,
 * and only when, every field the dsh card requires is present. Returns the
 * original raw string when no faithful rewrite exists, so the card degrades to
 * the generic body instead of a fabricated one.
 *
 * - codex `commandExecution` → `{command, description}` (codex has no
 *   description; dsh's bash card requires one for a non-persistent shell, so we
 *   synthesise it from the tool name only — never from the command content).
 * - cursor `execute` → `{command}` plus a fixed description.
 * - codex `fileChange`/cursor edit keep their own shapes; dsh's diff card
 *   cannot parse them, so they stay generic unless the adapter put a dsh-shaped
 *   `meta.diffs` on the result (which the gateway passes through verbatim).
 */
export function normalizeToolInput(view, rawInput) {
  if (typeof rawInput !== 'string' || rawInput === '') return rawInput
  let args
  try {
    args = JSON.parse(rawInput)
  } catch {
    return rawInput
  }
  if (args === null || typeof args !== 'object' || Array.isArray(args)) return rawInput
  if (view === 'bash' && typeof args.command !== 'string') {
    if (typeof args.cmd === 'string') args.command = args.cmd
    else return rawInput
  }
  if (view === 'bash' && typeof args.description !== 'string') {
    // dsh's bash tool always carries a description; derive one only from the
    // command's first line, which is what dsh itself shows as the row summary.
    const first = String(args.command ?? '').split('\n', 1)[0].trim()
    args.description = first.length > 0 ? first : 'Run command'
  }
  return JSON.stringify(args)
}
