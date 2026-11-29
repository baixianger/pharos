import type { MachinePageQuery } from '@/data/machine-page-query'

/** URL/search selection for the production workspace shell. */
export type ChannelTab = 'discussion' | 'tasks' | 'superagent'
export type WorkspaceSection = 'home' | 'sessions' | 'channels' | 'machines' | 'superagent'
export type WorkspaceSelection = {
  projectId?: string
  nodeId?: string
  /** @deprecated wire/search alias — prefer nodeId */
  machineId?: string
  sessionId?: string
  channelId?: string
  threadId?: string
  tab?: ChannelTab
} & MachinePageQuery
