// @vitest-environment jsdom
import { cleanup, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'
import { ContextMeter } from './context-meter'

afterEach(() => { cleanup() })

describe('ContextMeter', () => {
  it('renders an explicit unknown state when percent is missing', () => {
    render(<ContextMeter percent={null} />)
    const meter = screen.getByRole('meter', { name: 'Context window usage' })
    expect(meter.getAttribute('data-context-percent')).toBe('unknown')
    expect(screen.getByText('Context usage unknown')).toBeTruthy()
  })

  it('shifts tone near full while showing used/limit', () => {
    render(<ContextMeter percent={92} usedTokens={184_000} windowTokens={200_000} />)
    const meter = screen.getByRole('meter')
    expect(meter.getAttribute('data-context-percent')).toBe('92')
    expect(meter.getAttribute('aria-valuenow')).toBe('92')
    expect(screen.getByText(/184,000 \/ 200,000/)).toBeTruthy()
  })

  it('renders a compact ring without caption text', () => {
    render(<ContextMeter size="sm" percent={40} />)
    expect(screen.getByRole('meter').getAttribute('data-context-percent')).toBe('40')
    expect(screen.queryByText('Context window')).toBeNull()
  })
})
