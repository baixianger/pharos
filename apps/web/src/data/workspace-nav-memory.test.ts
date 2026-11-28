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
  it('persists the last channel panel and session selection', () => {
    rememberChannelNav({ channelId: 'c1', panel: 'kanban' })
    rememberSessionNav({ machineId: 'm1', sessionId: 's1' })
    rememberMachineNav({ nodeId: 'n1' })
    expect(readWorkspaceNavMemory()).toEqual({
      channels: { channelId: 'c1', panel: 'kanban' },
      sessions: { machineId: 'm1', sessionId: 's1' },
      machines: { nodeId: 'n1' },
    })
    rememberChannelNav({ threadId: 'th' })
    expect(readWorkspaceNavMemory().channels).toEqual({ channelId: 'c1', panel: 'kanban', threadId: 'th' })
  })
})
