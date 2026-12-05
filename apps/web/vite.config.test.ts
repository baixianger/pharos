import { describe, expect, it, vi } from 'vitest'
import { EventEmitter } from 'node:events'
import { createWebConfig } from './vite.config'
import type { ProxyOptions } from 'vite'

const proxy = createWebConfig().server!.proxy!
const owner = proxy['^/owner(?:/|\\?|$)'] as ProxyOptions
const api = proxy['^/api(?:/|\\?|$)'] as ProxyOptions
const bypass = (entry: ProxyOptions, method: string, url: string) => entry.bypass!({ method, url } as never, {} as never, {} as never)
describe('development proxy boundaries', () => {
  it('uses an explicitly selected integration Server and trusts only that Web port', () => {
    const integration = createWebConfig('http://127.0.0.1:64779', 5174)
    const api = integration.server!.proxy!['^/api(?:/|\\?|$)'] as ProxyOptions
    expect(integration.server).toMatchObject({ host: '127.0.0.1', port: 5174, strictPort: true })
    expect(api.target).toBe('http://127.0.0.1:64779')
    expect(api.headers).toEqual({ host: '127.0.0.1:64779' })
    const events = new EventEmitter(); api.configure!(events as never, {} as never)
    for (const event of ['proxyReq', 'proxyReqWs']) {
      for (const origin of ['http://127.0.0.1:5174', 'http://127.0.0.1:5173', 'https://foreign.test']) {
        const headers = new Map<string, unknown>([['origin', origin]])
        events.emit(event, { getHeader: (name: string) => headers.get(name), setHeader: (name: string, value: string) => headers.set(name, value) })
        expect(headers.get('origin')).toBe(origin.endsWith(':5174') ? 'http://127.0.0.1:64779' : origin)
      }
    }
    for (const target of ['http://user:pass@127.0.0.1:64779', 'file:///tmp/server', 'https://server.test/path', 'http://remote.test', 'http://192.168.1.2:64779']) expect(() => createWebConfig(target, 5174)).toThrow()
  })
  it('only sends allowed owner reads, removes cookies and strips response cookies', () => {
    for (const path of ['/owner/api/v1/hosts', '/owner/api/v1/projects', '/owner/api/v1/machines/a/sessions', '/owner/api/v1/machines/a/usage']) expect(bypass(owner, 'GET', path)).toBeUndefined()
    expect(bypass(owner, 'POST', '/owner/api/v1/projects')).toBe(false)
    expect(bypass(owner, 'GET', '/owner/api/v1/channels')).toBe(false)
    const events = new EventEmitter(); owner.configure!(events as never, {} as never)
    const removeHeader = vi.fn(); events.emit('proxyReq', { removeHeader }); expect(removeHeader).toHaveBeenCalledWith('cookie')
    const response = { headers: { 'set-cookie': ['opaque'], 'content-type': 'application/json' } }; events.emit('proxyRes', response)
    expect(response.headers).not.toHaveProperty('set-cookie')
  })
  it('routes the full hosted API to the deployed Server, including streams and writes', () => {
    expect(api.target).toBe('https://pharos.constpi.com')
    expect(api.changeOrigin).toBe(true)
    expect(api.headers).toEqual({ host: 'pharos.constpi.com' })
    expect(api.ws).toBe(true)
    expect(api.bypass).toBeUndefined()
    const pattern = new RegExp('^/api(?:/|\\?|$)')
    for (const path of ['/api/v1/me', '/api/v1/tenants/t/nodes', '/api/v1/tenants/t/channels/c/stream']) expect(pattern.test(path)).toBe(true)
    expect(pattern.test('/api-example')).toBe(false)
  })
  it('translates local browser headers for HTTP and WebSocket without trusting foreign origins', () => {
    const events = new EventEmitter(); api.configure!(events as never, {} as never)
    for (const event of ['proxyReq', 'proxyReqWs']) {
      for (const origin of ['http://127.0.0.1:5173', 'http://localhost:5173', undefined]) {
        const headers = new Map<string, unknown>([['origin', origin], ['referer', 'http://127.0.0.1:5173/machines?tab=usage'], ['cookie', 'session=opaque']])
        events.emit(event, { getHeader: (name: string) => headers.get(name), setHeader: (name: string, value: string) => headers.set(name, value) })
        expect(headers.get('origin')).toBe('https://pharos.constpi.com')
        expect(headers.get('referer')).toBe('https://pharos.constpi.com/machines?tab=usage')
        expect(headers.get('cookie')).toBe('session=opaque')
      }
      for (const origin of ['https://foreign.test', 'null', 'http://127.0.0.1:9999', undefined]) {
        const headers = new Map<string, unknown>([['origin', origin], ['referer', 'https://foreign.test/page']])
        events.emit(event, { getHeader: (name: string) => headers.get(name), setHeader: (name: string, value: string) => headers.set(name, value) })
        expect(headers.get('origin')).toBe(origin)
        expect(headers.get('referer')).toBe('https://foreign.test/page')
      }
    }
  })
})
