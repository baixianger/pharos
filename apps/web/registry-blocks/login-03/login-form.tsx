import type { ReactNode } from 'react'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'

/** Adapted from @shadcn/login-03; the caller supplies the real authentication form. */
export function LoginForm({ title, description, children }: { title: string; description: string; children: ReactNode }) {
  return <div className="flex w-full max-w-sm flex-col gap-6"><Card><CardHeader className="text-center"><CardTitle className="text-xl">{title}</CardTitle><CardDescription>{description}</CardDescription></CardHeader><CardContent>{children}</CardContent></Card></div>
}
