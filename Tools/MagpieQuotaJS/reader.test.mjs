import { test } from 'node:test'
import assert from 'node:assert/strict'
import { mkdtemp, writeFile, chmod, symlink, readFile, cp } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { spawnSync } from 'node:child_process'
import { collect, revision } from './reader.mjs'

const report = () => ({ payloadVersion: 1, upstreamRevision: revision, object: 'list', failures: {}, data: [{ provider: 'cursor', kind: 'subscription', user: 'fixture', readAt: '2026-11-17T12:00:00Z', windows: [{ name: 'Weekly', used: 30 }] }] })

test('transient failures preserve source time; account changes and denial discard old account', async () => {
  const old = report()
  const transient = await collect(old, async () => { throw new Error('private upstream diagnostic') })
  assert.equal(transient.data[0].asOf, old.data[0].readAt)
  assert.equal(transient.failures.cursor, 'native_quota_read_failed')
  for (const code of ['native_sign_in_changed','native_access_refused','native_sign_in_unavailable']) {
    const result = await collect(old, async () => { throw Object.assign(new Error('private'),{code}) })
    assert.equal(result.data.length,0)
    assert.equal(result.failures.cursor,code)
  }
})

test('passive process reads only its private cache and preserves original sample time', async () => {
  const profile = await mkdtemp(join(tmpdir(),'pharos-cursor-test-'))
  const cache = join(profile,'quota-cache.json')
  const original = JSON.stringify(report())
  await writeFile(cache,original,{mode:0o600})
  const run = (input, path = profile) => spawnSync(process.execPath,[new URL('./reader.mjs',import.meta.url).pathname,'--profile',path],{input,encoding:'utf8',env:{...process.env,PATH:'/pharos-no-executables'}})
  const result = run(JSON.stringify({payloadVersion:1,refresh:false}))
  assert.equal(result.status,0)
  assert.equal(JSON.parse(result.stdout).data[0].asOf,report().data[0].readAt)
  assert.equal(await readFile(cache,'utf8'),original)
  assert.notEqual(run('{"payloadVersion":1,"refresh":false,"provider":"other"}').status,0)
  const linked = profile+'-link'
  await symlink(profile,linked)
  assert.notEqual(run('{"payloadVersion":1,"refresh":false}',linked).status,0)
  await chmod(cache,0o644)
  assert.notEqual(run('{"payloadVersion":1,"refresh":false}').status,0)
})


test('bundled reader runs from a path containing spaces and a hash', async () => {
  const directory=await mkdtemp(join(tmpdir(),'pharos quota #'))
  const bundle=join(directory,'bundle # with spaces')
  await cp(new URL('.',import.meta.url),bundle,{recursive:true})
  const profile=join(directory,'profile')
  const result=spawnSync(process.execPath,[join(bundle,'reader.mjs'),'--profile',profile],{input:JSON.stringify({payloadVersion:1,refresh:false}),encoding:'utf8',env:{...process.env,PATH:'/pharos-no-executables'}})
  assert.equal(result.status,0)
  assert.equal(JSON.parse(result.stdout).object,'list')
})
