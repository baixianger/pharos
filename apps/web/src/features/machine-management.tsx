import { useEffect, useRef, useState } from "react"
import { Plus, Trash2 } from "lucide-react"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog"
import { toast } from "@/components/ui/sonner"
import {
  MachineManagementError,
  removeMachine,
} from "@/data/machine-management"
import {
  CodeBlock,
  CodeBlockHeader,
  CodeBlockTitle,
  CodeBlockActions,
  CodeBlockContent,
  CodeBlockCopyButton,
} from "@/components/ui/code-block"

const INSTALL =
  "curl -fsSL https://raw.githubusercontent.com/baixianger/pharos/main/Scripts/install.sh | PHAROS_INSTALL_ONLY=1 sh"

export function AddMachine({
  tenant,
  serverOrigin = import.meta.env.DEV
    ? (import.meta.env.VITE_PHAROS_SERVER_ORIGIN || "https://pharos.constpi.com")
    : window.location.origin,
}: {
  tenant: string
  serverOrigin?: string
}) {
  const quote = (value: string) => `'${value.replace(/'/g, "'\\''")}'`
  const setup = `~/.local/bin/pharos-node setup --base-url ${quote(serverOrigin)} --origin ${quote(new URL(serverOrigin).origin)} --tenant ${quote(tenant)}`
  return (
    <Dialog>
      <DialogTrigger
        render={
          <Button
            variant="ghost"
            size="icon-xs"
            aria-label="Add machine"
            title="Add machine"
          />
        }
      >
        <Plus />
      </DialogTrigger>
      <DialogContent>
        <DialogTitle>Add machine</DialogTitle>
        <DialogDescription className="sr-only">
          Install and pair a Node on the target machine.
        </DialogDescription>
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-2 text-sm">
          <dt className="text-muted-foreground">Platform</dt>
          <dd>macOS 13+ · Apple Silicon</dd>
          <dt className="text-muted-foreground">Server</dt>
          <dd className="break-all">{serverOrigin}</dd>
          <dt className="text-muted-foreground">Workspace</dt>
          <dd className="break-all">{tenant}</dd>
        </dl>
        {[
          ["Install on target machine", INSTALL],
          ["Pair with this workspace", setup],
        ].map(([label, command]) => (
          <CodeBlock key={label} size="sm">
            <CodeBlockHeader>
              <CodeBlockTitle>{label}</CodeBlockTitle>
              <CodeBlockActions>
                <CodeBlockCopyButton
                  value={command}
                  aria-label={`Copy ${label.toLowerCase()}`}
                />
              </CodeBlockActions>
            </CodeBlockHeader>
            <CodeBlockContent wrap>{command}</CodeBlockContent>
          </CodeBlock>
        ))}
      </DialogContent>
    </Dialog>
  )
}

export function RemoveMachine({
  tenant,
  nodeId,
  name,
  onRemoved,
  onRefresh,
}: {
  tenant: string
  nodeId: string
  name: string
  onRemoved: () => void
  onRefresh: () => void
}) {
  const [open, setOpen] = useState(false)
  const [pending, setPending] = useState(false)
  const [uncertain, setUncertain] = useState(false)
  const controller = useRef<AbortController | null>(null)
  useEffect(() => () => controller.current?.abort(), [])
  async function remove() {
    const request = new AbortController()
    controller.current = request
    setPending(true)
    try {
      await removeMachine(tenant, nodeId, request.signal)
      if (request.signal.aborted) return
      toast.success("Machine removed", { id: `remove-machine:${nodeId}` })
      setOpen(false)
      onRemoved()
    } catch (error) {
      if (request.signal.aborted) return
      const status =
        error instanceof MachineManagementError ? error.status : undefined
      const unknown = status === undefined || status >= 500
      setUncertain(unknown)
      if (!unknown)
        toast.error(
          status === 401
            ? "Sign in required"
            : status === 403
              ? "Removal not permitted"
              : "Could not remove machine",
          { id: `remove-machine:${nodeId}` }
        )
    } finally {
      if (!request.signal.aborted) setPending(false)
    }
  }
  return (
    <Dialog
      open={open}
      onOpenChange={(value, details) => {
        if (pending) details.cancel()
        else setOpen(value)
      }}
    >
      <DialogTrigger
        render={
          <Button variant="ghost" size="sm" aria-label={`Remove ${name}`} />
        }
      >
        <Trash2 />
        Remove
      </DialogTrigger>
      <DialogContent showCloseButton={!pending}>
        <DialogTitle>Remove {name}?</DialogTitle>
        <DialogDescription className="sr-only">
          Revoke this machine's workspace access. Local projects and session
          history are preserved.
        </DialogDescription>
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-2 text-sm">
          <dt className="text-muted-foreground">Workspace access</dt>
          <dd>Will be revoked</dd>
          <dt className="text-muted-foreground">Local files and history</dt>
          <dd>Preserved</dd>
        </dl>
        {uncertain && (
          <span role="status" className="text-sm">
            Removal unconfirmed
          </span>
        )}
        <DialogFooter>
          <DialogClose render={<Button variant="outline" disabled={pending} />}>
            Cancel
          </DialogClose>
          {uncertain ? (
            <Button
              variant="outline"
              onClick={() => {
                setOpen(false)
                onRefresh()
              }}
            >
              Refresh machines
            </Button>
          ) : (
            <Button
              variant="destructive"
              disabled={pending}
              onClick={() => void remove()}
            >
              {pending ? "Removing…" : "Remove machine"}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
