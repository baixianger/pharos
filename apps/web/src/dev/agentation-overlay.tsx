import { Agentation } from 'agentation'

/** Loaded only when `import.meta.env.DEV` is true (see App.tsx lazy gate). */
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
