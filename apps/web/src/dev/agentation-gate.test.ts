import { describe, expect, it } from 'vitest'
import { shouldMountAgentation } from './agentation-gate'

describe('Agentation DEV gate', () => {
  it('mounts in DEV or when the test-server flag is set', () => {
    expect(shouldMountAgentation(true, undefined)).toBe(true)
    expect(shouldMountAgentation(false, undefined)).toBe(false)
    expect(shouldMountAgentation(false, '1')).toBe(true)
    expect(shouldMountAgentation(false, true)).toBe(true)
    expect(shouldMountAgentation(false, '0')).toBe(false)
  })
})
