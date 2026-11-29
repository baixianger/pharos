import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

describe('Agentation App wiring', () => {
  it('keeps agentation out of App static imports (production DCE path)', () => {
    const app = readFileSync(resolve(import.meta.dirname, 'src/App.tsx'), 'utf8')
    expect(app).not.toMatch(/from ['"]agentation['"]/)
    expect(app).not.toMatch(/from ['"].*agentation-overlay['"]/)
    expect(app).toMatch(/import\.meta\.env\.DEV/)
    expect(app).toMatch(/VITE_PHAROS_AGENTATION/)
    expect(app).toMatch(/agentation-overlay/)
  })
})
