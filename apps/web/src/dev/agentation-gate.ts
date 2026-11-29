/** Agentation mounts in Vite DEV, or when a test-server build sets `VITE_PHAROS_AGENTATION=1`. */
export function shouldMountAgentation(
  dev: boolean = import.meta.env.DEV,
  agentation: string | boolean | undefined = import.meta.env.VITE_PHAROS_AGENTATION,
): boolean {
  return dev === true || agentation === true || agentation === '1'
}
