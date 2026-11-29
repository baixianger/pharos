#!/usr/bin/env node
/**
 * Evidence replay server for the Sessions-tab center pane.
 *
 * Serves the built `public/dsh-session/` exactly as `pharos-web` does, and — only when a
 * fixture set is given — injects one external classic script that assigns
 * `globalThis.__PHAROS_REPLAY__` to a real-capture fixture set. The page and its
 * Host transport are then byte-identical to production; the dsh client and
 * `src/pharos-host/*` run unchanged.
 *
 * This exists because the box cannot build Rust (see
 * work/phase-3b/DESIGN.md §0): real provider sessions are rendered from
 * faithful capture replays, never from hand-authored pixels. It is NOT part of
 * the shipped asset tree.
 *
 * Usage:
 *   node scripts/replay-server.mjs [--root ../public/dsh-session] [--port 4173]
 *                                  [--fixture smoke] [--fixtures-dir src/pharos-host/fixtures]
 */
import { createServer } from 'node:http'
import { readFile, stat } from 'node:fs/promises'
import { extname, join, normalize, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const here = fileURLToPath(new URL('.', import.meta.url))
const args = process.argv.slice(2)
const option = (name, fallback) => {
  const index = args.indexOf(`--${name}`)
  return index === -1 ? fallback : args[index + 1]
}
const root = resolve(option('root', join(here, '..', '..', 'public', 'dsh-session')))
const fixturesDir = resolve(option('fixtures-dir', join(here, '..', 'src', 'pharos-host', 'fixtures')))
const fixture = option('fixture', '')
const port = Number(option('port', '4173'))

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.webp': 'image/webp',
  '.gif': 'image/gif',
  '.woff': 'font/woff',
  '.woff2': 'font/woff2',
  '.ttf': 'font/ttf',
  '.otf': 'font/otf',
  '.map': 'application/json; charset=utf-8',
  '.md': 'text/markdown; charset=utf-8',
  '.txt': 'text/plain; charset=utf-8',
}

let replay = null
if (fixture !== '') {
  const path = join(fixturesDir, `${fixture}.json`)
  replay = JSON.parse(await readFile(path, 'utf8'))
  replay.name = replay.name ?? fixture
}

const REPLAY_SCRIPT = '/__pharos_replay__.js'
const replaySource =
  replay === null ? '' : `globalThis.__PHAROS_REPLAY__ = ${JSON.stringify(replay)};\n`

const injectReplay = (html) => {
  if (replay === null) return html
  const tag = `<script defer src="${REPLAY_SCRIPT}"></script>`
  // Load before app.js so the Host transport sees the fixture set on install.
  return html.replace('<script defer src="app.js"></script>', `${tag}\n    <script defer src="app.js"></script>`)
}

const server = createServer(async (request, response) => {
  try {
    const url = new URL(request.url ?? '/', `http://${request.headers.host ?? '127.0.0.1'}`)
    if (url.pathname === REPLAY_SCRIPT && replay !== null) {
      response.writeHead(200, { 'content-type': MIME['.js'], 'cache-control': 'no-store' })
      response.end(replaySource)
      return
    }
    if (url.pathname === '/__pharos_replay__') {
      response.writeHead(200, { 'content-type': MIME['.json'], 'cache-control': 'no-store' })
      response.end(JSON.stringify(replay === null ? null : replay.name))
      return
    }
    const target = url.pathname === '/' ? '/workspace.html' : url.pathname
    const path = resolve(root, normalize(target).replace(/^(\.\.[/\\])+/, '').replace(/^[/\\]+/, ''))
    if (!path.startsWith(root)) {
      response.writeHead(403)
      response.end('forbidden')
      return
    }
    let info
    try {
      info = await stat(path)
    } catch {
      response.writeHead(404)
      response.end('not found')
      return
    }
    const file = info.isDirectory() ? join(path, 'index.html') : path
    const bytes = await readFile(file)
    const ext = extname(file).toLowerCase()
    const body = ext === '.html' ? injectReplay(bytes.toString('utf8')) : bytes
    response.writeHead(200, {
      'content-type': MIME[ext] ?? 'application/octet-stream',
      'cache-control': 'no-store',
    })
    response.end(body)
  } catch (error) {
    response.writeHead(500)
    response.end(String(error))
  }
})

server.listen(port, '127.0.0.1', () => {
  console.log(
    `pharos replay server: http://127.0.0.1:${String(port)}/workspace.html  root=${root}  fixture=${replay === null ? 'none' : String(replay.name)}`,
  )
})
