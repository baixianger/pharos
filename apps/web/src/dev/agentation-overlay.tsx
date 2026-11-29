import { Agentation } from 'agentation'

/** Loaded only when App's DEV / VITE_PHAROS_AGENTATION gate is true. */
export function AgentationOverlay() {
  const endpoint = typeof import.meta.env.VITE_AGENTATION_ENDPOINT === 'string'
    ? import.meta.env.VITE_AGENTATION_ENDPOINT.trim()
    : ''
  return (
    <Agentation
      appName="Pharos web"
      {...(endpoint ? { endpoint } : {})}
    />
  )
}
