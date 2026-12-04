import { useSyncExternalStore } from "react"

const MOBILE_BREAKPOINT = 768
const subscribe = (changed: () => void) => {
  const media = window.matchMedia(`(max-width: ${MOBILE_BREAKPOINT - 1}px)`)
  media.addEventListener("change", changed)
  return () => media.removeEventListener("change", changed)
}
const snapshot = () => window.innerWidth < MOBILE_BREAKPOINT

export function useIsMobile() {
  return useSyncExternalStore(subscribe, snapshot, () => false)
}
