/// <reference types="vitest/config" />
import { resolve } from 'node:path'
import type { ClientRequest } from 'node:http'
import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { defineConfig, type ProxyOptions } from 'vite'

const devOrigin = 'http://127.0.0.1:5173'
const serverOrigin = 'https://pharos.constpi.com'
const localOrigins = new Set([devOrigin, 'http://localhost:5173'])

// Only Web runs locally; API and streams use the deployed Server over TLS.
// Only this development UI's origins are translated, never foreign origins.
function serverProxy(): ProxyOptions {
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
export default defineConfig({
  plugins: [react(), tailwindcss()],
  test: {
    // Isolated Session harness lives beside apps/web but uses node:test, not vitest.
    exclude: ['**/node_modules/**', '**/dist/**', 'dsh-session-build/**', 'public/dsh-session/**'],
  },
  server: { host: '127.0.0.1', port: 5173, strictPort: true,
    // Native file events missed agent edits on this Mac; keep live styling reliable.
    watch: { usePolling: true, interval: 250 },
    proxy: {
    '^/auth(?:/|\\?|$)': serverProxy(),
    '^/api(?:/|\\?|$)': serverProxy(),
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
})
