import test from 'node:test'
import assert from 'node:assert/strict'
import {createOwnerSession} from '../../apps/web/src/data/owner-session.ts'
const conn={source:'node-owner',endpoint:'http://127.0.0.1:1111',principalId:'p',hostId:'m',authorizationRevision:'r',bearerToken:'synthetic'}
test('receipt read uses selected owner scope and rejects mismatched identities',async()=>{
 let wrong=false,calls=[]
 const fetcher=async input=>{let url=String(input);calls.push(url);if(url.endsWith('/hosts'))return Response.json({hosts:[{hostId:'m',isThisHost:true}]});if(url.endsWith('/machines/m/sessions'))return Response.json({machineId:'m',sessions:[{machineId:'m',sessionId:'s'}]});return Response.json({sessionId:'s',requestId:wrong?'other':'rid',state:'running',turn:{sessionId:'s',turnId:'t'}})}
 const owner=createOwnerSession(conn,{machineId:'m',sessionId:'s'},fetcher)
 assert.equal((await owner.invoke('requestReceipt',['s','rid'])).turn.turnId,'t');wrong=true;await assert.rejects(owner.invoke('requestReceipt',['s','rid']),/Invalid submission receipt/);await assert.rejects(owner.invoke('requestReceipt',['foreign','rid']),/scope mismatch/);assert.equal(calls.filter(x=>x.endsWith('/requests/rid')).length,2);owner.close()
})
