// Record-only client provenance. The server never feeds these values back into
// chat payloads or model history, and they never authorize anything.
const INSTANCE_KEY = 'pharos.clientInstance'
function instanceId(): string {
  try {
    let value = localStorage.getItem(INSTANCE_KEY)
    if (!value) {
      value = typeof crypto !== 'undefined' && 'randomUUID' in crypto ? crypto.randomUUID() : `${Date.now()}-${Math.random().toString(16).slice(2)}`
      localStorage.setItem(INSTANCE_KEY, value)
    }
    return value
  } catch {
    return ''
  }
}
export function clientOriginHeaders(): Record<string, string> {
  const headers: Record<string, string> = { 'X-Pharos-Client': 'web' }
  const instance = instanceId()
  if (instance) headers['X-Pharos-Client-Instance'] = instance
  return headers
}
// Tag every same-origin request the Web app makes, not just the two message
// wrappers. Cross-origin requests never receive the installation id.
function sameOrigin(input: RequestInfo | URL): boolean {
  const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url
  if (url.startsWith('/')) return true
  try {
    return typeof location !== 'undefined' && new URL(url, location.href).origin === location.origin
  } catch {
    return false
  }
}
export function withClientOrigin(fetcher: typeof fetch): typeof fetch {
  return (async (input: RequestInfo | URL, init?: RequestInit) => {
    if (!sameOrigin(input)) return fetcher(input, init)
    const headers = new Headers(init?.headers)
    for (const [name, value] of Object.entries(clientOriginHeaders())) {
      if (!headers.has(name)) headers.set(name, value)
    }
    return fetcher(input, { ...init, headers })
  }) as typeof fetch
}
let installed = false
export function installClientOriginFetch(): void {
  if (installed || typeof globalThis.fetch !== 'function') return
  installed = true
  globalThis.fetch = withClientOrigin(globalThis.fetch.bind(globalThis))
}
