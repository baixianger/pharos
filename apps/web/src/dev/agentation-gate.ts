/** DEV-only gate for Agentation. Production builds replace `import.meta.env.DEV` with false. */
export function shouldMountAgentation(dev: boolean = import.meta.env.DEV): boolean {
  return dev === true
}
