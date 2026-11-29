/**
 * Page bootstrap globals for the dsh client shell.
 *
 * The dsh Host injects these as inline <script> rows into its own index.html
 * (see the upstream dsh-web-app boot rows). Pharos keeps its CSP free of
 * 'unsafe-inline', so the same values are installed from the bundled classic
 * IIFE before AppWebEntry.run() materializes any plugin.
 */
import type { ThemePreference } from './pharos-types'

declare global {
  // eslint-disable-next-line no-var
  var __DSH_SHORTCUTS_CONFIG__: unknown
  // eslint-disable-next-line no-var
  var __DSH_MODELS_ONBOARDING__: unknown
  // eslint-disable-next-line no-var
  var __DSH_REMOTE_ACCESS__: unknown
  // eslint-disable-next-line no-var
  var __DSH_CONNECTION_RECOVERY__: unknown
  // eslint-disable-next-line no-var
  var __DSH_DOCUMENT_PREVIEW_CONFIG__: unknown
}

/** Theme chosen for this Pharos webview; defaults to the system preference. */
export function currentThemePreference(): ThemePreference {
  const query = new URLSearchParams(globalThis.location?.search ?? '')
  const fromQuery = query.get('theme')
  if (fromQuery === 'light' || fromQuery === 'dark' || fromQuery === 'system') return fromQuery
  try {
    const stored = globalThis.localStorage?.getItem('pharos.theme')
    if (stored === 'light' || stored === 'dark' || stored === 'system') return stored
  } catch {
    // file:// origins may deny storage access; fall through to the system value.
  }
  return 'system'
}

/**
 * Install the pre-boot palette selector and font variables exactly as dsh's
 * boot-theme body script does, so the first paint matches the final theme.
 */
export function applyBootTheme(preference: ThemePreference): void {
  const systemDark =
    preference === 'system' &&
    typeof matchMedia !== 'undefined' &&
    matchMedia('(prefers-color-scheme: dark)').matches
  const dark = preference === 'dark' || systemDark
  const root = document.documentElement
  const body = document.body
  root.dataset.dsThemeSource = preference
  body.toggleAttribute('data-ds-dark-theme', dark)
  body.style.setProperty('--dsh-content-font-size', '14px')
  body.style.setProperty('--dsh-code-font-size', '11px')
  body.style.setProperty('--dsh-terminal-font-size', '13px')
}

/** Install the injected settings globals (same payloads the dsh Host embeds). */
export function installBootGlobals(): void {
  const g = globalThis as Record<string, unknown>
  g.__DSH_SHORTCUTS_CONFIG__ ??= { stopSequenceMs: 500 }
  g.__DSH_MODELS_ONBOARDING__ ??= { credentialOnboarding: false }
  g.__DSH_REMOTE_ACCESS__ ??= { type: 'baseline', owner: true }
  g.__DSH_CONNECTION_RECOVERY__ ??= {
    backoffBaseMs: 500,
    backoffFactor: 2,
    backoffMaxMs: 10000,
    generationReadyWarnMs: 3000,
    generationReadyTimeoutMs: 15000,
  }
  g.__DSH_DOCUMENT_PREVIEW_CONFIG__ ??= {
    office: { maxCachedEntries: 8, maxCachedBytes: 67108864, maxPending: 8, maxReaders: 32 },
    excel: { maxBytes: 16777216, maxCells: 250000, timeoutMs: 15000 },
  }
}
