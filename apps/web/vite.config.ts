/// <reference types="vitest/config" />
import { resolve } from 'node:path'
import type { ClientRequest } from 'node:http'
import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { defineConfig, loadEnv, type ProxyOptions, type UserConfig } from 'vite'

const defaultServerOrigin = 'https://pharos.constpi.com'

// API and streams use the selected real Server; TLS verification stays enabled.
// Only this development UI's origins are translated, never foreign origins.
function serverProxy(serverOrigin: string, localOrigins: Set<string>): ProxyOptions {
  return {
    target: serverOrigin,
    changeOrigin: true,
    headers: { host: new URL(serverOrigin).host },
    cookieDomainRewrite: '',
    ws: true,
    configure(proxy) {
      const rewrite = (request: ClientRequest) => {
        const origin = request.getHeader('origin')
        const referer = request.getHeader('referer')
        let refererUrl: URL | undefined
        try { if (typeof referer === 'string') refererUrl = new URL(referer) } catch { /* Leave invalid headers for the Server to reject. */ }
        if (typeof origin === 'string' && localOrigins.has(origin)) {
          request.setHeader('origin', serverOrigin)
        } else if (origin === undefined && refererUrl && localOrigins.has(refererUrl.origin)) {
          // Same-origin browser GETs omit Origin; cookie-authenticated APIs need it.
          request.setHeader('origin', serverOrigin)
        }
        if (refererUrl && localOrigins.has(refererUrl.origin)) {
          request.setHeader('referer', `${serverOrigin}${refererUrl.pathname}${refererUrl.search}`)
        }
      }
      proxy.on('proxyReq', rewrite)
      proxy.on('proxyReqWs', rewrite)
    },
  }
}

// The development listener stays on loopback. No credentials are stored by the proxy.
export function createWebConfig(target = defaultServerOrigin, port = 5173): UserConfig {
  const parsed = new URL(target)
  const loopback = ['127.0.0.1', 'localhost', '[::1]'].includes(parsed.hostname)
  if (!(parsed.protocol === 'https:' || (parsed.protocol === 'http:' && loopback)) || parsed.username || parsed.password || parsed.search || parsed.hash || parsed.pathname !== '/' || !Number.isInteger(port) || port < 1 || port > 65535) throw new Error('Invalid Web development Server origin or port')
  const serverOrigin = parsed.origin
  const localOrigins = new Set([`http://127.0.0.1:${port}`, `http://localhost:${port}`])
  return {
  plugins: [react(), tailwindcss()],
  test: {
    // Isolated Session harness lives beside apps/web but uses node:test, not vitest.
    exclude: ['**/node_modules/**', '**/dist/**', 'dsh-session-build/**', 'public/dsh-session/**'],
  },
  server: { host: '127.0.0.1', port, strictPort: true,
    // Native file events missed agent edits on this Mac; keep live styling reliable.
    watch: { usePolling: true, interval: 250 },
    proxy: {
    '^/auth(?:/|\\?|$)': serverProxy(serverOrigin, localOrigins),
    '^/api(?:/|\\?|$)': serverProxy(serverOrigin, localOrigins),
    '^/owner(?:/|\\?|$)': {
      target: 'http://127.0.0.1:18790',
      bypass(request) {
        const path = (request.url ?? '').split('?')[0]
        if (request.method !== 'GET' || !/^\/owner\/api\/v1\/(?:hosts|projects|machines\/[^/]+\/(?:sessions|usage))$/.test(path)) return false
      },
      rewrite: path => path.replace(/^\/owner/, ''),
      configure(proxy) {
        proxy.on('proxyReq', request => { request.removeHeader('cookie') })
        proxy.on('proxyRes', response => { delete response.headers['set-cookie'] })
      },
    },
  } },
  resolve: { alias: { '@': resolve(import.meta.dirname, './src') } },
  }
}

export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, import.meta.dirname, '')
  return createWebConfig(env.VITE_PHAROS_SERVER_ORIGIN ?? defaultServerOrigin, Number(env.PHAROS_WEB_PORT ?? '5173'))
})
