/// <reference types="vitest/config" />
import { resolve } from 'node:path'
import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'
import { hostedFixturePlugin } from './src/dev/hosted-fixture-middleware.ts'

// Development loopback routing only. No credentials are stored by the proxy.
export default defineConfig({
  plugins: [hostedFixturePlugin(), react(), tailwindcss()],
  test: {
    // Isolated Session harness lives beside apps/web but uses node:test, not vitest.
    exclude: ['**/node_modules/**', '**/dist/**', 'dsh-session-build/**', 'public/dsh-session/**'],
  },
  server: { proxy: {
    '^/auth(?:/|\\?|$)': { target: 'http://127.0.0.1:38767' },
    '^/api/v1/tenants/[^/?]+/projects(?:/[^/?]+/locations)?(?:\\?.*)?$': {
      target: 'http://127.0.0.1:38767',
      bypass(request) {
        const path = (request.url ?? '').split('?')[0]
        const list = /^\/api\/v1\/tenants\/[^/]+\/projects$/.test(path)
        const location = /^\/api\/v1\/tenants\/[^/]+\/projects\/[^/]+\/locations$/.test(path)
        if (!(list && (request.method === 'GET' || request.method === 'POST')) && !(location && request.method === 'PUT')) return false
      },
    },
    '^/api/v1/(?:me|tenants(?:/[^/?]+)?)(?:\\?.*)?$': {
      target: 'http://127.0.0.1:38767',
      bypass(request) { if (request.method !== 'GET') return false },
    },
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
