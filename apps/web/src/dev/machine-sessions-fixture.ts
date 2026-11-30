/**
 * DEV / screenshot-only Sessions table rows.
 * Enabled only when `VITE_PHAROS_MACHINE_FIXTURE=1` (or Vite DEV) AND `?mfixture=1`.
 * Never invents data on the real Machine page without that flag.
 */
import type { DiscoveredProject, LocalSession, MachineInventory } from '@/data/machine-read'

const at = (minsAgo: number) => new Date(Date.now() - minsAgo * 60_000).toISOString()

export const MACHINE_SESSIONS_FIXTURE_SESSIONS: LocalSession[] = [
  {
    nodeId: 'fixture-node',
    sessionId: 'fix-s1',
    title: 'Flush card grid joints',
    agentType: 'cursor',
    status: 'working',
    updatedAt: at(3),
    workspacePath: '/Users/pai/personal/pharos',
    model: 'composer',
    tokensUsed: 128_400,
    resumeCommand: 'cursor agent --resume fx-s1',
  },
  {
    nodeId: 'fixture-node',
    sessionId: 'fx-s2',
    title: 'Sessions table density',
    agentType: 'codex',
    status: 'idle',
    updatedAt: at(18),
    workspacePath: '/Users/pai/personal/pharos',
    model: 'gpt-5.1-codex',
    tokensUsed: 42_010,
  },
  {
    nodeId: 'fixture-node',
    sessionId: 'fx-s3',
    title: 'Waiting on approval',
    agentType: 'claude',
    status: 'waiting_human',
    updatedAt: at(45),
    workspacePath: '/Users/pai/work/notes',
    model: 'opus',
    tokensUsed: 8_200,
  },
  {
    nodeId: 'fixture-node',
    sessionId: 'fx-s4',
    title: 'Done probe',
    agentType: 'dsh',
    status: 'offline',
    updatedAt: at(120),
    workspacePath: '/Users/pai/personal/pharos',
    model: 'glm',
    tokensUsed: 1_100,
    archived: true,
  },
  {
    nodeId: 'fixture-node',
    sessionId: 'fx-s5',
    title: 'Error path',
    agentType: 'gemini',
    status: 'error',
    updatedAt: at(8),
    workspacePath: '/tmp/scratch',
    model: 'gemini-3',
  },
  {
    nodeId: 'fixture-node',
    sessionId: 'fx-s6',
    title: 'Branch worktree session',
    agentType: 'cursor',
    status: 'idle',
    updatedAt: at(60),
    workspacePath: '/Users/pai/personal/pharos-wt',
    model: 'composer',
    tokensUsed: 3_300,
  },
]

export const MACHINE_SESSIONS_FIXTURE_PROJECTS: DiscoveredProject[] = [
  {
    path: '/Users/pai/personal/pharos',
    name: 'pharos',
    remoteKey: 'github.com/pai/pharos',
    kind: 'git',
    branch: 'work/channel-thread-core',
    sessionCount: 3,
    agentTypes: ['cursor', 'codex', 'dsh'],
  },
  {
    path: '/Users/pai/personal/pharos-wt',
    name: 'pharos',
    remoteKey: 'github.com/pai/pharos',
    kind: 'worktree',
    branch: 'work/sessions-table',
    sessionCount: 1,
    agentTypes: ['cursor'],
  },
  {
    path: '/Users/pai/work/notes',
    name: 'notes',
    remoteKey: 'github.com/pai/notes',
    kind: 'git',
    branch: 'main',
    sessionCount: 1,
    agentTypes: ['claude'],
  },
]

export function machineSessionsFixtureInventory(nodeId: string): MachineInventory {
  return {
    nodeId,
    inventoryStale: false,
    staleProviders: [],
    observation: { status: 'available', source: 'fixture', sampledAt: new Date().toISOString() },
    sessions: MACHINE_SESSIONS_FIXTURE_SESSIONS.map(s => ({ ...s, nodeId })),
    sourceComplete: true,
  }
}

/** True only for explicit screenshot / local DEV fixture use. */
export function isMachineSessionsFixtureEnabled(flag?: string): boolean {
  if (flag !== '1') return false
  return Boolean(import.meta.env.DEV) || import.meta.env.VITE_PHAROS_MACHINE_FIXTURE === '1'
}
