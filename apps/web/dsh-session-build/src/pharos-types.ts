/** Shared page types for the Sessions-tab dsh mount. */

export type ThemePreference = 'light' | 'dark' | 'system'

/** Explicit capture-replay data set injected by the box evidence screenshot server. */
export interface PharosReplayData {
  name?: string
  home?: string
  sessions?: unknown[]
  history?: Record<string, unknown[]>
  progress?: Record<string, unknown>
  config?: Record<string, unknown>
  interactions?: Record<string, unknown>
  events?: unknown[]
}

declare global {
  // eslint-disable-next-line no-var
  var __PHAROS_REPLAY__: PharosReplayData | undefined
  // eslint-disable-next-line no-var
  var __pharosHostGateway: unknown
}
