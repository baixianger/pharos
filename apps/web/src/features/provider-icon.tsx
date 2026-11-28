import { Terminal } from 'lucide-react'
const icons:Record<string,string>={codex:'codex',deepseek:'deepseek',dsh:'deepseek',claude:'claudecode','claude-code':'claudecode',claudecode:'claudecode',gemini:'gemini'}
export function ProviderIcon({provider}:{provider:string|null|undefined}){
 const icon=icons[(provider??'').trim().toLowerCase()]
 return icon?<img data-icon="inline-start" src={`/provider-icons/${icon}-color.svg`} alt="" className="size-4 shrink-0"/>:<Terminal data-icon="inline-start" />
}
