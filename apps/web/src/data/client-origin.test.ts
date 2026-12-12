import { describe, expect, it, vi } from 'vitest'
import { installClientOriginFetch, withClientOrigin } from './client-origin'
describe('client origin fetch wrapper', () => {
  it('tags same-origin requests and keeps caller headers', async () => {
    const calls: { url: string; headers: Headers }[] = []
    const fake = (async (input: RequestInfo | URL, init?: RequestInit) => {
      calls.push({ url: String(input), headers: new Headers(init?.headers) })
      return new Response('{}')
    }) as typeof fetch
    const wrapped = withClientOrigin(fake)
    await wrapped('/api/v1/tenants/t/channels', { headers: { 'Content-Type': 'application/json' } })
    await wrapped('https://example.com/x')
    expect(calls[0].headers.get('x-pharos-client')).toBe('web')
    if (typeof localStorage !== 'undefined') expect(calls[0].headers.get('x-pharos-client-instance')).toBeTruthy()
    expect(calls[0].headers.get('content-type')).toBe('application/json')
    expect(calls[1].headers.get('x-pharos-client')).toBeNull()
  })
  it('installs once', () => {
    const original = globalThis.fetch
    const spy = vi.fn(original)
    globalThis.fetch = spy as typeof fetch
    installClientOriginFetch()
    installClientOriginFetch()
    expect(globalThis.fetch).not.toBe(spy)
  })
})
