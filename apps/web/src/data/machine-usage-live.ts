import { parseMachineUsage, type MachineUsage } from '@/data/machine-read'

export type MachineUsageLiveHandlers = {
  onSnapshot: (usage: MachineUsage) => void
  onError?: (error: Error) => void
  onClose?: () => void
}

/** Subscribe to Server-relayed live machine usage. Closes on abort / leave. */
export function subscribeMachineUsageLive(
  tenantId: string,
  nodeId: string,
  handlers: MachineUsageLiveHandlers,
): () => void {
  if (!tenantId.trim() || !nodeId.trim() || tenantId === '.' || nodeId === '.') {
    handlers.onError?.(new Error('Invalid path'))
    return () => {}
  }
  const protocol = globalThis.location.protocol === 'https:' ? 'wss:' : 'ws:'
  const url = `${protocol}//${globalThis.location.host}/api/v1/tenants/${encodeURIComponent(tenantId)}/nodes/${encodeURIComponent(nodeId)}/usage/stream`
  let socket: WebSocket | undefined
  let closed = false
  try {
    socket = new WebSocket(url)
  } catch (error) {
    handlers.onError?.(error instanceof Error ? error : new Error('WebSocket failed'))
    return () => {}
  }
  socket.onmessage = event => {
    if (closed) return
    try {
      const frame = JSON.parse(String(event.data)) as { type?: string; snapshot?: unknown }
      if (frame?.type !== 'machineUsage' || frame.snapshot == null) return
      handlers.onSnapshot(parseMachineUsage(frame.snapshot, nodeId))
    } catch (error) {
      handlers.onError?.(error instanceof Error ? error : new Error('Invalid usage frame'))
    }
  }
  socket.onerror = () => {
    if (!closed) handlers.onError?.(new Error('Usage stream error'))
  }
  socket.onclose = () => {
    if (!closed) handlers.onClose?.()
  }
  return () => {
    closed = true
    try {
      socket?.close()
    } catch {
      /* ignore */
    }
  }
}
