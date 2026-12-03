import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('../../', import.meta.url))
const base = ['compose', '-f', 'Deploy/pharos-server/compose.yaml']
const cleanEnv = { ...process.env }
delete cleanEnv.PHAROS_WORKER_CONFIG_FILE
function run(args, env = cleanEnv) {
  return spawnSync('docker', [...base, ...args], { cwd: root, env, encoding: 'utf8' })
}
const plain = run(['config', '--format', 'json'])
assert.equal(plain.status, 0, plain.stderr)
const server = JSON.parse(plain.stdout).services.server
assert.ok(!(server.command ?? []).includes('/run/pharos/worker.json'))
assert.ok(!server.volumes.some((mount) => mount.target === '/run/pharos/worker.json'))
const missing = run(['-f', 'Deploy/pharos-server/compose.worker.yaml', 'config'])
assert.notEqual(missing.status, 0, 'explicit worker override must require a config path')
const enabled = run(['-f', 'Deploy/pharos-server/compose.worker.yaml', 'config', '--format', 'json'], {
  ...cleanEnv, PHAROS_WORKER_CONFIG_FILE: '/synthetic/worker.json',
})
assert.equal(enabled.status, 0, enabled.stderr)
const configured = JSON.parse(enabled.stdout).services.server
assert.equal(configured.command.at(-1), '/run/pharos/worker.json')
const mounts = configured.volumes.filter((mount) => mount.target === '/run/pharos/worker.json')
assert.equal(mounts.length, 1)
assert.equal(mounts[0].source, '/synthetic/worker.json')
assert.equal(mounts[0].read_only, true)
// Compose may omit the false default when rendering normalized JSON.
assert.equal(mounts[0].bind?.create_host_path ?? false, false)
console.log('PASS: default worker remains unconfigured; opt-in requires a read-only explicit config')
