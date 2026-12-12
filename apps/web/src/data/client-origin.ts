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
