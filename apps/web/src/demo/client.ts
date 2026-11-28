import type { Board, Channel, Conversation, Host, MachineSessions, Message, Thread } from '@/data/client'

// Deliberately synthetic records, only selected in Demo mode.
const hosts: Host[] = [
  { hostId: 'demo-mac-mini', displayName: 'Demo Mac mini', reachable: true, isThisHost: false, agents: [{ provider: 'Codex', installed: true, loggedIn: true, capabilities: ['sessions'], probe: 'Demo' }] },
  { hostId: 'demo-laptop', displayName: 'Demo laptop', reachable: false, isThisHost: false, agents: [] },
]
const channels: Channel[] = [{ channelId: 'demo-project', title: 'Demo project', unreadCount: 2 }, { channelId: 'demo-operations', title: 'Demo operations', unreadCount: 0 }]
const threads: Thread[] = [{ channelId: 'demo-project', threadId: 'demo-review', title: 'Review the workspace', status: 'open', unreadCount: 1 }]
export const demoClient = {
  async listProjects(): Promise<import('@/data/client').Project[]> { return [
    { projectId: 'demo-alpha', name: 'Demo project', projectPath: '/demo/alpha', locations: [{ hostId: 'demo-mac-mini', path: '/demo/alpha' }, { hostId: 'demo-laptop', path: '/other/alpha' }], trackedDevices: [], activeSessionsCount: 0 },
    { projectId: 'demo-beta', name: 'Demo project', projectPath: '/demo/beta', locations: [{ hostId: 'demo-mac-mini', path: '/demo/beta' }], trackedDevices: [], activeSessionsCount: 0 },
  ] },
  async listHosts(): Promise<Host[]> { return hosts },
  async listMachineSessions(hostId: string): Promise<MachineSessions> {
    const offline = hostId === 'demo-laptop'
    return { machineId: hostId, inventoryStale: offline, staleProviders: offline ? ['Codex'] : [], observation: { status: offline ? 'stale' : 'available', source: 'Demo snapshot', ...(offline ? { reason: 'owner_unreachable' } : {}) }, sessions: [{ sessionId: 'demo-session', machineId: hostId, workspacePath: offline ? '/other/alpha' : '/demo/alpha', title: offline ? 'Earlier planning session' : 'Workspace implementation', agentType: 'Codex', status: offline ? 'snapshot' : 'idle', updatedAt: '2026-11-22T12:00:00Z' }, ...(!offline ? [{ sessionId: 'demo-beta-session', machineId: hostId, workspacePath: '/demo/beta', title: 'Second project', agentType: 'Codex', status: 'idle', updatedAt: '2026-11-22T11:00:00Z' }, { sessionId: 'demo-unassigned', machineId: hostId, title: 'Unassigned session', agentType: 'Codex', status: 'idle', updatedAt: '2026-11-22T10:00:00Z' }] : [])] }
  },
  async listChannels(): Promise<Channel[]> { return channels },
  async listThreads(channelId: string): Promise<Thread[]> { return threads.filter(t => t.channelId === channelId) },
  async listMessages(conversation: Conversation): Promise<Message[]> { return [{ id: 'demo-message', conversation: { ...conversation, kind: conversation.threadId ? 'thread' : 'channel' }, senderId: 'demo-member', senderName: 'Demo member', text: conversation.threadId ? 'This is a synthetic thread message.' : 'This is a synthetic channel message.', timestamp: '2026-11-22T12:00:00Z', receipt: 'demo' }] },
  async getKanban(channelId: string): Promise<Board> { return { channelId, cards: channelId === 'demo-project' ? [{ cardId: 'demo-card', channelId, title: 'Review the workspace', status: 'todo', position: 0 }] : [] } },
}

export const demoAttention = ['Approval: Review workspace plan', 'Question: Confirm handoff', 'Blocked task: Waiting for input']
