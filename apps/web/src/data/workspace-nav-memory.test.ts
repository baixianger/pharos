// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest'
import {
  readWorkspaceNavMemory,
  rememberChannelNav,
  rememberMachineNav,
  rememberSessionNav,
} from './workspace-nav-memory'

afterEach(() => { localStorage.clear() })

describe('workspace nav memory', () => {
  it('persists the last channel panel and session selection per account scope', () => {
    rememberChannelNav('u1:t1', { channelId: 'c1', panel: 'kanban' })
    rememberSessionNav('u1:t1', { machineId: 'm1', sessionId: 's1' })
    rememberMachineNav('u1:t1', { nodeId: 'n1' })
    expect(readWorkspaceNavMemory('u1:t1')).toEqual({
      channels: { channelId: 'c1', panel: 'kanban' },
      sessions: { machineId: 'm1', sessionId: 's1' },
      machines: { nodeId: 'n1' },
    })
    rememberChannelNav('u1:t1', { threadId: 'th' })
    expect(readWorkspaceNavMemory('u1:t1').channels).toEqual({ channelId: 'c1', panel: 'kanban', threadId: 'th' })
    expect(readWorkspaceNavMemory('u1:t2')).toEqual({})
    rememberChannelNav('u1:t2', { channelId: 'other' })
    expect(readWorkspaceNavMemory('u1:t1').channels?.channelId).toBe('c1')
    expect(readWorkspaceNavMemory('u1:t2').channels?.channelId).toBe('other')
  })
})
