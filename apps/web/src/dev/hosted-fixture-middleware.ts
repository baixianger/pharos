import type { Plugin } from 'vite'
import { matchHostedFixture, type HostedFixtureId } from './hosted-fixture-data.ts'

function readFixture(): HostedFixtureId | null {
  const value = process.env.VITE_PHAROS_HOSTED_FIXTURE
  return value === 'empty' || value === 'populated' ? value : null
}

/** Vite DEV middleware: serve Hosted auth/API fixtures before the loopback proxy. */
export function hostedFixturePlugin(): Plugin {
  return {
    name: 'pharos-hosted-fixture',
    configureServer(server) {
      const fixture = readFixture()
      if (!fixture) return
      server.middlewares.use((request, response, next) => {
        const url = request.url ?? ''
        const pathname = url.split('?')[0] ?? ''
        if (!pathname.startsWith('/auth') && !pathname.startsWith('/api')) {
          next()
          return
        }
        const method = (request.method ?? 'GET').toUpperCase()
        const matched = matchHostedFixture(fixture, method, pathname)
        if (!matched) {
          next()
          return
        }
        response.statusCode = matched.status
        response.setHeader('Content-Type', 'application/json')
        response.setHeader('Cache-Control', 'no-store')
        response.end(JSON.stringify(matched.body))
      })
    },
  }
}
