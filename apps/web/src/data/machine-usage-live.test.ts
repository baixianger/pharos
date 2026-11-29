import { afterEach, describe, expect, it, vi } from 'vitest'
import { subscribeMachineUsageLive } from './machine-usage-live'

class FakeSocket {
  static instances: FakeSocket[] = []
  onmessage: ((ev: { data: string }) => void) | null = null
  onerror: (() => void) | null = null
  onclose: (() => void) | null = null
  closed = false
  url: string
  constructor(url: string) {
    this.url = url
    FakeSocket.instances.push(this)
  }
  close() { this.closed = true }
  emit(data: unknown) { this.onmessage?.({ data: JSON.stringify(data) }) }
}

afterEach(() => {
  FakeSocket.instances = []
  vi.unstubAllGlobals()
})

describe('subscribeMachineUsageLive', () => {
  it('parses machineUsage frames and closes on unsubscribe', () => {
    vi.stubGlobal('WebSocket', FakeSocket as unknown as typeof WebSocket)
    vi.stubGlobal('location', { protocol: 'https:', host: 'mac-pro.example.ts.net' })
    const onSnapshot = vi.fn()
    const stop = subscribeMachineUsageLive('t1', 'n1', { onSnapshot })
    const socket = FakeSocket.instances[0]!
    expect(socket.url).toBe('wss://mac-pro.example.ts.net/api/v1/tenants/t1/nodes/n1/usage/stream')
    socket.emit({
      type: 'machineUsage',
      observedAtMs: 1,
      snapshot: {
        machineId: 'n1',
        displayName: 'Desk',
        reachable: true,
        updatedAt: '2026-11-29T00:00:00Z',
        providers: [],
        systemMetrics: { cpuPercent: 11 },
      },
    })
    expect(onSnapshot).toHaveBeenCalledWith(expect.objectContaining({
      nodeId: 'n1',
      systemMetrics: expect.objectContaining({ cpuPercent: 11 }),
    }))
    stop()
    expect(socket.closed).toBe(true)
  })
})
