import { describe, expect, it, vi } from 'vitest'
import { EventEmitter } from 'node:events'
import config from './vite.config'
import type { ProxyOptions, UserConfig } from 'vite'

const proxy = (config as UserConfig).server!.proxy!
const owner = proxy['^/owner(?:/|\\?|$)'] as ProxyOptions
const project = proxy['^/api/v1/tenants/[^/?]+/projects(?:/[^/?]+/locations)?(?:\\?.*)?$'] as ProxyOptions
const bypass = (entry: ProxyOptions, method: string, url: string) => entry.bypass!({ method, url } as never, {} as never, {} as never)
describe('development proxy boundaries', () => {
  it('only sends allowed owner reads, removes cookies and strips response cookies', () => {
    for (const path of ['/owner/api/v1/hosts', '/owner/api/v1/projects', '/owner/api/v1/machines/a/sessions', '/owner/api/v1/machines/a/usage']) expect(bypass(owner, 'GET', path)).toBeUndefined()
    expect(bypass(owner, 'POST', '/owner/api/v1/projects')).toBe(false)
    expect(bypass(owner, 'GET', '/owner/api/v1/channels')).toBe(false)
    const events = new EventEmitter(); owner.configure!(events as never, {} as never)
    const removeHeader = vi.fn(); events.emit('proxyReq', { removeHeader }); expect(removeHeader).toHaveBeenCalledWith('cookie')
    const response = { headers: { 'set-cookie': ['opaque'], 'content-type': 'application/json' } }; events.emit('proxyRes', response)
    expect(response.headers).not.toHaveProperty('set-cookie')
  })
  it('permits only Project list/create and location attach methods', () => {
    const base = '/api/v1/tenants/t/projects'
    expect(bypass(project, 'GET', base)).toBeUndefined()
    expect(bypass(project, 'POST', base)).toBeUndefined()
    expect(bypass(project, 'PUT', `${base}/p/locations`)).toBeUndefined()
    expect(bypass(project, 'DELETE', base)).toBe(false)
    expect(bypass(project, 'GET', `${base}/p/locations`)).toBe(false)
    expect(bypass(project, 'POST', `${base}/p/locations`)).toBe(false)
  })
})
