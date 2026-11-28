import { Alert, AlertDescription } from '@/components/ui/alert'
import { useEffect, useMemo, useRef, useState } from "react"
import { Button } from "@/components/ui/button"
import { MachineDetails } from "@/features/machine-details"
import {
  createGuardedMachineReader,
  resolveOwnerDirectoryMachine,
  type MachineScope,
} from "@/data/owner-machine-access"
import {
  MachineReadError,
  type MachineReader,
  type OwnerConnection,
} from "@/data/machine-read"
import type { DirectoryNode } from "@/data/hosted-directory"
type Props = {
  connection: OwnerConnection
  principal: string
  tenant: string
  node: DirectoryNode
  onSelectSession: (machineId: string, sessionId: string) => void
}
export function OpenDirectoryMachine(p: Props) {
  const connectionEpoch = useMemo(() => {
    if (
      !p.connection.endpoint ||
      !p.connection.bearerToken ||
      !p.connection.authorizationRevision ||
      !p.connection.principalId
    )
      return "invalid"
    return crypto.randomUUID()
  }, [
    p.connection.endpoint,
    p.connection.bearerToken,
    p.connection.authorizationRevision,
    p.connection.principalId,
  ])
  return (
    <Machine
      key={JSON.stringify([
        p.principal,
        p.tenant,
        p.node.nodeId,
        p.node.ownerPrincipalId,
        p.connection.hostId,
        p.connection.authorizationRevision,
        connectionEpoch,
      ])}
      {...p}
    />
  )
}
function Machine({
  connection,
  principal,
  tenant,
  node,
  onSelectSession,
}: Props) {
  const scope = useMemo<MachineScope>(
    () => ({ connection, principal, tenant, node }),
    [connection, principal, tenant, node]
  )
  const [reader, setReader] = useState<MachineReader | null>(null),
    [pending, setPending] = useState(false),
    [error, setError] = useState("")
  const active = useRef(new Set<AbortController>())
  const selection = useRef<AbortController | null>(null)
  const generation = useRef(0)
  const mounted = useRef(false)
  const guard = useRef<ReturnType<typeof createGuardedMachineReader> | null>(
    null
  )
  useEffect(() => {
    mounted.current = true
    const controllers = active.current
    const generationRef = generation
    return () => {
      mounted.current = false
      generationRef.current++
      for (const controller of controllers) controller.abort()
      controllers.clear()
      selection.current = null
      guard.current?.close()
      guard.current = null
    }
  }, [])
  async function open() {
    if (pending) return
    const c = new AbortController()
    active.current.add(c)
    setPending(true)
    setError("")
    try {
      await resolveOwnerDirectoryMachine(scope, c.signal)
      if (c.signal.aborted) return
      guard.current?.close()
      const nextGuard = createGuardedMachineReader(scope, () => {
        if (mounted.current && guard.current === nextGuard) {
          generation.current++
          selection.current?.abort()
          selection.current = null
          guard.current = null
          setReader(null)
          setError("Machine access unavailable.")
        }
      })
      guard.current = nextGuard
      setReader(nextGuard.reader)
    } catch (e) {
      if (!c.signal.aborted) {
        setReader(null)
        setError(
          e instanceof MachineReadError && e.kind === "offline"
            ? "Connection unavailable. Try again."
            : "Machine access unavailable."
        )
      }
    } finally {
      active.current.delete(c)
      if (!c.signal.aborted && mounted.current) setPending(false)
    }
  }
  async function select(machineId: string, sessionId: string) {
    const current = guard.current
    if (!current || machineId !== connection.hostId) return
    selection.current?.abort()
    const c = new AbortController()
    const epoch = ++generation.current
    selection.current = c
    active.current.add(c)
    try {
      await current.authorize(c.signal)
      if (
        mounted.current &&
        !c.signal.aborted &&
        generation.current === epoch &&
        guard.current === current
      )
        onSelectSession(machineId, sessionId)
    } catch {
      if (
        mounted.current &&
        !c.signal.aborted &&
        generation.current === epoch
      ) {
        setReader(null)
        setError("Machine access unavailable.")
      }
    } finally {
      active.current.delete(c)
      if (selection.current === c) selection.current = null
    }
  }
  return reader ? (
    <MachineDetails
      reader={reader}
      displayName={node.displayName}
      onSelectSession={(m, s) => void select(m, s)}
    />
  ) : (
    <>
      <Button disabled={pending} onClick={() => void open()}>
        Connect machine
      </Button>
      {error && <Alert variant="destructive"><AlertDescription>{error}</AlertDescription></Alert>}
    </>
  )
}
