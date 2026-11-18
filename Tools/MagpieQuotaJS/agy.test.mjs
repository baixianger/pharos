import { test } from 'node:test'
import assert from 'node:assert/strict'
import { nativeAGYQuota } from './agy.mjs'
import { parseUsageReport } from './agy-cli/usage.mjs'
import { collect } from './reader.mjs'

const sign = () => ({token:{access_token:'owned-fixture',refresh_token:'owned-fixture-refresh',expiry:'2099-01-01T00:00:00Z'}})
const data = {groups:[{name:'Gemini',buckets:[{bucketId:'five_hour',remainingFraction:0.75,resetTime:'2099-01-01T00:00:00Z'}]}]}
const usage = async (executable,options) => {
  assert.equal(executable,'owned-CLI-fixture')
  assert.equal(options.direct,true)
  assert.equal(options.tempRoot,'/owned-temp')
  const raw = await options.quota({deadline:Date.now()+1000,version:'1.5.9'})
  return parseUsageReport({status:'SUCCESS',command:{name:'usage',data:raw}})
}
const deps = () => ({resolve:async ()=>'owned-CLI-fixture',read:async()=>sign(),usage,quota:async options=>{assert.deepEqual(await options.stored(),sign());return data}})

test('AGY uses direct library quota and leaves unverified identity and plan unknown', async () => {
  const card=await nativeAGYQuota('/owned-temp',deps())
  assert.equal(card.provider,'antigravity')
  assert.equal(card.user,undefined)
  assert.equal(card.plan,undefined)
  assert.equal(card.windows[0].used,25)
  assert.ok(card.readAt)
  assert.equal(card.token,undefined)
})

test('missing CLI/auth, changed account and refusal never run sign-in or retain that source', async () => {
  await assert.rejects(nativeAGYQuota('/owned-temp',{...deps(),resolve:async()=>null,read:async()=>{throw new Error('must not read credentials')}}),e=>e.code==='native_quota_provider_unsupported')
  await assert.rejects(nativeAGYQuota('/owned-temp',{...deps(),read:async()=>null}),e=>e.code==='native_sign_in_unavailable')
  let reads=0
  await assert.rejects(nativeAGYQuota('/owned-temp',{...deps(),read:async()=>({token:{access_token:++reads===1?'one':'two'}}),quota:async()=>data}),e=>e.code==='native_sign_in_changed')
  await assert.rejects(nativeAGYQuota('/owned-temp',{...deps(),quota:async()=>{throw Object.assign(new Error('private'),{kind:'auth'})}}),e=>e.code==='native_access_refused')
})

test('AGY failure retains only its own dated cache and does not duplicate Cursor quota', async () => {
  const old={data:[{provider:'cursor',readAt:'2026-11-01T00:00:00Z'},{provider:'antigravity',readAt:'2026-11-02T00:00:00Z'}]}
  const failed=await collect(old,async()=>{throw new Error('private')},'antigravity')
  assert.equal(failed.data.length,1)
  assert.equal(failed.data[0].provider,'antigravity')
  assert.equal(failed.data[0].asOf,'2026-11-02T00:00:00Z')
})
