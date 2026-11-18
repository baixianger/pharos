// Pharos adapter for the current Magpie AGY CLI quota library. Only --version
// and its direct quota path run: no agy prompt, browser sign-in or native writes.
import { stat } from 'node:fs/promises'
import { homedir } from 'node:os'
import { agyCandidates } from './agy-cli/platform.mjs'
import { storedToken } from './agy-cli/signin.mjs'
import { fetchUsage, readQuotaDirect } from './agy-cli/usage.mjs'

function fail(code) { throw Object.assign(new Error(code), { code }) }
async function resolveAGY() {
  for (const candidate of agyCandidates(process.env,homedir())) {
    if (await stat(candidate).then(s => s.isFile(),() => false)) return candidate
  }
  return null
}

export async function nativeAGYQuota(tempRoot, { resolve = resolveAGY, read = storedToken, usage = fetchUsage, quota = readQuotaDirect } = {}) {
  const privacy = (process.env.MAGPIE_NO_ACCOUNTS || '').trim().toLowerCase()
  if (privacy && privacy !== '0' && privacy !== 'false') fail('native_sign_in_unavailable')
  const executable = await resolve()
  if (!executable) fail('native_quota_provider_unsupported')
  let nativeFailure
  try {
    const result = await usage(executable, {
      direct: true, tempRoot, timeoutMs: 6000,
      quota: async options => {
        const before = await read()
        if (!before?.token || (!before.token.access_token && !before.token.refresh_token)) {
          nativeFailure='native_sign_in_unavailable'; fail(nativeFailure)
        }
        const data = await quota({...options,stored:async () => before})
        const after = await read()
        if (JSON.stringify(after)!==JSON.stringify(before)) {
          nativeFailure='native_sign_in_changed'; fail(nativeFailure)
        }
        return data
      },
    })
    // The upstream usage report establishes windows, not verified identity or
    // plan. Leave both unknown rather than borrow a cached profile elsewhere.
    return { provider:'antigravity', name:'Antigravity', kind:'subscription', windows:result.windows,
      ...(result.windows?.some(w => Number.isFinite(w.used)) ? {readAt:new Date().toISOString()} : {}) }
  } catch (error) {
    if (nativeFailure) fail(nativeFailure)
    if (error?.kind==='auth' || /\b(401|403)\b/.test(error?.message || '')) fail('native_access_refused')
    fail('native_quota_read_failed')
  }
}
