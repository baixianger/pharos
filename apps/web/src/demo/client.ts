import type {
  Board,
  Channel,
  Conversation,
  Host,
  MachineSessions,
  Message,
  Project,
  Thread,
} from '@/data/client'

export type DemoFixtureId = 'empty' | 'populated'

export const DEMO_FIXTURE_OPTIONS = [
  { id: 'empty', label: 'Empty (just signed in)' },
  { id: 'populated', label: 'Populated workspace' },
] as const

// Deliberately synthetic records, only selected in Demo mode.
const populatedHosts: Host[] = [
  {
    hostId: 'demo-mac-mini',
    displayName: 'Demo Mac mini',
    reachable: true,
    isThisHost: false,
    agents: [
      {
        provider: 'Codex',
        installed: true,
        loggedIn: true,
        capabilities: ['sessions'],
        probe: 'Demo',
      },
    ],
  },
  {
    hostId: 'demo-laptop',
    displayName: 'Demo laptop',
    reachable: false,
    isThisHost: false,
    agents: [],
  },
]
const populatedChannels: Channel[] = [
  { channelId: 'demo-project', title: 'Demo project', unreadCount: 2 },
  { channelId: 'demo-operations', title: 'Demo operations', unreadCount: 0 },
]
const populatedThreads: Thread[] = [
  {
    channelId: 'demo-project',
    threadId: 'demo-review',
    title: 'Review the workspace',
    status: 'open',
    unreadCount: 1,
  },
]
const populatedProjects: Project[] = [
  {
    projectId: 'demo-alpha',
    name: 'Demo project',
    projectPath: '/demo/alpha',
    locations: [
      { nodeId: 'demo-mac-mini', path: '/demo/alpha' },
      { nodeId: 'demo-laptop', path: '/other/alpha' },
    ],
    trackedDevices: [],
    activeSessionsCount: 0,
  },
  {
    projectId: 'demo-beta',
    name: 'Demo project',
    projectPath: '/demo/beta',
    locations: [{ nodeId: 'demo-mac-mini', path: '/demo/beta' }],
    trackedDevices: [],
    activeSessionsCount: 0,
  },
]
const populatedAttention = [
  'Approval: Review workspace plan',
  'Question: Confirm handoff',
  'Blocked task: Waiting for input',
]

const emptyMachineSessions = (hostId: string): MachineSessions => ({
  machineId: hostId,
  inventoryStale: false,
  staleProviders: [],
  observation: { status: 'available', source: 'Demo' },
  sessions: [],
})

const populatedMachineSessions = (hostId: string): MachineSessions => {
  const offline = hostId === 'demo-laptop'
  return {
    machineId: hostId,
    inventoryStale: offline,
    staleProviders: offline ? ['Codex'] : [],
    observation: {
      status: offline ? 'stale' : 'available',
      source: 'Demo snapshot',
      ...(offline ? { reason: 'owner_unreachable' } : {}),
    },
    sessions: [
      {
        sessionId: 'demo-session',
        machineId: hostId,
        workspacePath: offline ? '/other/alpha' : '/demo/alpha',
        title: offline ? 'Earlier planning session' : 'Workspace implementation',
        agentType: 'Codex',
        status: offline ? 'snapshot' : 'idle',
        updatedAt: '2026-11-22T12:00:00Z',
      },
      ...(!offline
        ? [
            {
              sessionId: 'demo-beta-session',
              machineId: hostId,
              workspacePath: '/demo/beta',
              title: 'Second project',
              agentType: 'Codex',
              status: 'idle',
              updatedAt: '2026-11-22T11:00:00Z',
            },
            {
              sessionId: 'demo-unassigned',
              machineId: hostId,
              title: 'Unassigned session',
              agentType: 'Codex',
              status: 'idle',
              updatedAt: '2026-11-22T10:00:00Z',
            },
          ]
        : []),
    ],
  }
}

const populatedMessages = (conversation: Conversation): Message[] => [
  {
    id: 'demo-message',
    conversation: { ...conversation, kind: conversation.threadId ? 'thread' : 'channel' },
    senderId: 'demo-member',
    senderName: 'Demo member',
    text: conversation.threadId
      ? 'This is a synthetic thread message.'
      : 'This is a synthetic channel message.',
    timestamp: '2026-11-22T12:00:00Z',
    receipt: 'demo',
  },
]

const populatedKanban = (channelId: string): Board => ({
  channelId,
  cards:
    channelId === 'demo-project'
      ? [
          {
            cardId: 'demo-card',
            channelId,
            title: 'Review the workspace',
            status: 'todo',
            position: 0,
          },
        ]
      : [],
})

export function demoAttentionFor(fixture: DemoFixtureId): string[] {
  return fixture === 'empty' ? [] : [...populatedAttention]
}

export function createDemoClient(fixture: DemoFixtureId = 'populated') {
  if (fixture === 'empty') {
    return {
      async listProjects(): Promise<Project[]> {
        return []
      },
      async listHosts(): Promise<Host[]> {
        return []
      },
      async listMachineSessions(hostId: string): Promise<MachineSessions> {
        return emptyMachineSessions(hostId)
      },
      async listChannels(): Promise<Channel[]> {
        return []
      },
      async listThreads(_channelId: string): Promise<Thread[]> {
        return []
      },
      async listMessages(_conversation: Conversation): Promise<Message[]> {
        return []
      },
      async getKanban(channelId: string): Promise<Board> {
        return { channelId, cards: [] }
      },
    }
  }

  return {
    async listProjects(): Promise<Project[]> {
      return populatedProjects
    },
    async listHosts(): Promise<Host[]> {
      return populatedHosts
    },
    async listMachineSessions(hostId: string): Promise<MachineSessions> {
      return populatedMachineSessions(hostId)
    },
    async listChannels(): Promise<Channel[]> {
      return populatedChannels
    },
    async listThreads(channelId: string): Promise<Thread[]> {
      return populatedThreads.filter(t => t.channelId === channelId)
    },
    async listMessages(conversation: Conversation): Promise<Message[]> {
      return populatedMessages(conversation)
    },
    async getKanban(channelId: string): Promise<Board> {
      return populatedKanban(channelId)
    },
  }
}

export const demoClient = createDemoClient('populated')
export const demoAttention = demoAttentionFor('populated')