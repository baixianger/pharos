// Private Pharos quota entry point. Vendor auth/usage parsing is the pinned
// current Magpie community plugin. None of its model/agent hooks are called.
import { readFile, lstat, mkdir, writeFile, rename, unlink, realpath } from 'node:fs/promises'
import { randomUUID } from 'node:crypto'
import { resolve, join, isAbsolute } from 'node:path'
import { pathToFileURL } from 'node:url'
import { nativeAGYQuota } from './agy.mjs'
import { CursorAuthPlugin, pharosNativeToken, pharosNativeIdentity, pharosExpiry } from './index.mjs'

export const revision = '62645eceb78daf84e95e41acb1ddaf02b403daae'
const maxBytes = 512 * 1024
const empty = () => ({ payloadVersion: 1, upstreamRevision: revision, object: 'list', data: [], failures: {} })

export async function collect(old, source, provider = 'cursor') {
  try {
    const card = await source()
    return { ...empty(), data: [card] }
  } catch (error) {
    const reason = ['native_sign_in_unavailable', 'native_sign_in_changed', 'native_access_refused', 'native_quota_provider_unsupported'].includes(error?.code) ? error.code : 'native_quota_read_failed'
    const data = reason === 'native_quota_read_failed' ? old.data.filter(card => card.provider === provider).map(card => ({ ...card, ...(card.readAt ? { asOf: card.readAt } : {}) })) : []
    return { ...empty(), data, failures: { [provider]: reason } }
  }
}

function fail(code) { throw Object.assign(new Error(code), { code }) }

async function nativeQuota() {
  const privacy = (process.env.MAGPIE_NO_ACCOUNTS || '').trim().toLowerCase()
  if (privacy && privacy !== '0' && privacy !== 'false') fail('native_sign_in_unavailable')
  const token = await pharosNativeToken()
  if (!token || (pharosExpiry(token) && pharosExpiry(token) <= Date.now())) fail('native_sign_in_unavailable')
  const before = await pharosNativeIdentity(token)
  if (!before.email) fail('native_sign_in_unavailable')
  const hooks = await CursorAuthPlugin()
  // Supply the existing token as-is: no key exchange, browser login or CLI
  // renewal. The upstream CLI marker would run cursor-agent status near expiry.
  const result = await hooks.auth.usage(async () => ({ type: 'oauth', access: token, refresh: '', expires: pharosExpiry(token) }))
  const after = await pharosNativeToken(true)
  if (after !== token) fail('native_sign_in_changed')
  if (result.error) {
    if (/\b(401|403)\b|signed (out|in)|sign-in|unauthori[sz]ed|forbidden|token.*(expired|run out)/i.test(result.error)) fail('native_access_refused')
    fail('native_quota_read_failed')
  }
  return {
    provider: 'cursor', name: 'Cursor', kind: 'subscription', user: before.email,
    plan: result.plan || before.plan || '', windows: result.windows || [],
    ...(result.balance ? { balance: result.balance } : {}),
    // This process starts with no plugin cache. It stamps only a successful
    // bounded vendor read; passive reads preserve this time below.
    ...(result.windows?.length || result.balance ? { readAt: new Date().toISOString() } : {}),
  }
}

async function main() {
  if (process.argv.length !== 4 || process.argv[2] !== '--profile' || !isAbsolute(process.argv[3])) throw new Error('invalid invocation')
  let input = ''
  for await (const chunk of process.stdin) { input += chunk; if (Buffer.byteLength(input) > 8192) throw new Error('request too large') }
  const request = JSON.parse(input)
  if (request.payloadVersion !== 1 || typeof request.refresh !== 'boolean' || Object.keys(request).some(k => !['payloadVersion', 'refresh'].includes(k))) throw new Error('invalid request')
  const profile = resolve(process.argv[3])
  await mkdir(profile, { recursive: true, mode: 0o700 })
  const info = await lstat(profile)
  if (!info.isDirectory() || info.mode & 0o077) throw new Error('invalid profile')
  const path = join(profile, 'quota-cache.json')
  let old = empty()
  try {
    const info = await lstat(path)
    if (!info.isFile() || info.mode & 0o077 || info.size > maxBytes) throw new Error('invalid cache')
    old = JSON.parse(await readFile(path, 'utf8'))
    if (old.payloadVersion !== 1 || old.upstreamRevision !== revision || old.object !== 'list' || !Array.isArray(old.data) || old.data.some(c => !['cursor','antigravity'].includes(c.provider))) throw new Error('invalid cache')
  } catch (e) { if (e.code !== 'ENOENT') throw e }
  let report
  if (request.refresh) {
    const temporary = join(profile,'tmp')
    await mkdir(temporary,{recursive:true,mode:0o700})
    const tmpInfo = await lstat(temporary)
    if (!tmpInfo.isDirectory() || tmpInfo.mode & 0o077) throw new Error('invalid temporary profile')
    const readings = await Promise.all([collect(old,nativeQuota),collect(old,() => nativeAGYQuota(temporary),'antigravity')])
    report = {...empty(),data:readings.flatMap(r => r.data),failures:Object.assign({},...readings.map(r => r.failures))}
    const data = JSON.stringify(report)
    if (Buffer.byteLength(data) > maxBytes) throw new Error('cache too large')
    const tmp = join(profile, '.quota-' + randomUUID())
    try { await writeFile(tmp, data, { mode: 0o600, flag: 'wx' }); await rename(tmp, path) }
    finally { await unlink(tmp).catch(() => {}) }
  } else {
    // No native token, Keychain, identity or vendor function is called here.
    report = { ...old, data: old.data.map(c => ({ ...c, ...(c.readAt ? { asOf: c.readAt } : {}) })) }
  }
  process.stdout.write(JSON.stringify(report))
}

if (process.argv[1] && import.meta.url === pathToFileURL(await realpath(resolve(process.argv[1]))).href) {
  // Only a static error reaches stderr. No token, path or vendor error text.
  main().catch(() => { process.stderr.write('pharos native quota: unavailable\n'); process.exitCode = 1 })
}
