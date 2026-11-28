// @vitest-environment jsdom
import {afterEach,describe,it,expect} from 'vitest'
import {putNativeOperation,getNativeOperation,reconcileNativeOperations,clearNativeOperations,clearNativeOperation} from './native-human-pending'
afterEach(()=>sessionStorage.clear())
describe('native operation scope',()=>{
 it('retains only opaque operation metadata and filters a changed account',()=>{putNativeOperation(sessionStorage,'alice','tenant','channel','uuid');expect(getNativeOperation(sessionStorage,'alice','tenant','channel')).toBe('uuid');expect(getNativeOperation(sessionStorage,'bob','tenant','channel')).toBeNull();expect(()=>putNativeOperation(sessionStorage,'alice','tenant','channel','next')).toThrow();reconcileNativeOperations(sessionStorage,'bob');expect(getNativeOperation(sessionStorage,'alice','tenant','channel')).toBeNull()})
 it('clears only a confirmed matching operation and clears all at sign out',()=>{putNativeOperation(sessionStorage,'u','t','c','op');clearNativeOperation(sessionStorage,'u','t','c','wrong');expect(getNativeOperation(sessionStorage,'u','t','c')).toBe('op');clearNativeOperations(sessionStorage);expect(getNativeOperation(sessionStorage,'u','t','c')).toBeNull()})
})
