import { useSyncExternalStore, type CSSProperties } from "react"
import { Toaster as Sonner, toast } from "sonner"
const subscribe = (changed: () => void) => {
  const observer = new MutationObserver(changed)
  observer.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["class"],
  })
  return () => observer.disconnect()
}
const currentTheme = (): "light" | "dark" | "system" =>
  document.documentElement.classList.contains("dark")
    ? "dark"
    : document.documentElement.classList.contains("light")
      ? "light"
      : "system"

/** One notification surface. Persistent blockers stay beside their content. */
export function Toaster() {
  const theme = useSyncExternalStore(
    subscribe,
    currentTheme,
    () => "system" as const
  )
  return (
    <Sonner
      theme={theme}
      position="bottom-right"
      closeButton
      visibleToasts={3}
      toastOptions={{ duration: 4000 }}
      style={
        {
          "--normal-bg": "var(--popover)",
          "--normal-text": "var(--popover-foreground)",
          "--normal-border": "var(--border)",
          "--border-radius": "var(--radius)",
        } as CSSProperties
      }
    />
  )
}

export { toast }
