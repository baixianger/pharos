import { describe, expect, it } from 'vitest'
import { shouldMountAgentation } from './agentation-gate'

describe('Agentation DEV gate', () => {
  it('mounts only when DEV is true', () => {
    expect(shouldMountAgentation(true)).toBe(true)
    expect(shouldMountAgentation(false)).toBe(false)
  })
})
