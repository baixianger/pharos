import { Terminal } from 'lucide-react'

/** Magpie site icons (`usemagpie.ai/icons`, yetone MIT) → local `/provider-icons/*-color.svg`. */
const icons: Record<string, string> = {
  codex: 'codex',
  openai: 'openai',
  deepseek: 'deepseek',
  dsh: 'deepseek',
  claude: 'claudecode',
  'claude-code': 'claudecode',
  claudecode: 'claudecode',
  gemini: 'gemini',
  'gemini-cli': 'geminicli',
  geminicli: 'geminicli',
  agy: 'geminicli',
  antigravity: 'geminicli',
  cursor: 'cursor',
  'cursor-acp': 'cursor',
  'cursor-cli': 'cursor',
  opencode: 'opencode',
  goose: 'goose',
  pi: 'pi',
  copilot: 'githubcopilot',
  'github-copilot': 'githubcopilot',
  githubcopilot: 'githubcopilot',
  kimi: 'kimi',
  factory: 'factory',
  droid: 'factory',
  vscode: 'vscode',
}

export function ProviderIcon({ provider }: { provider: string | null | undefined }) {
  const icon = icons[(provider ?? '').trim().toLowerCase()]
  return icon ? (
    <img data-icon="inline-start" src={`/provider-icons/${icon}-color.svg`} alt="" className="size-4 shrink-0" />
  ) : (
    <Terminal data-icon="inline-start" />
  )
}
