import { pendingStorageKey,readPending,writePending,clearPending } from "@/data/superagent-desk"
import { HumanRequests } from "@/features/human-requests"
import { NativeHumanBoard } from "@/features/native-human-board"
import { useEffect, useMemo, useRef, useState } from "react"
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert"
import { Button } from "@/components/ui/button"
import {
  Card,
  CardContent,
  CardFooter,
  CardHeader,
  CardTitle,
} from "@/components/ui/card"
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Empty, EmptyHeader, EmptyTitle } from "@/components/ui/empty"
import { Skeleton } from "@/components/ui/skeleton"
import {
  createHostedClient,
  HostedError,
  type HostedChannel,
  type HostedTask,
} from "@/data/hosted-collaboration"
import {
  canReview,
  reviewableTasks,
  type HumanBoardClient,
  type HumanBoardIdentity,
} from "@/data/human-board"

export type HumanBoardProps = {
  tenant: string
  identity: HumanBoardIdentity
  /** Change on login, logout or credentials replacement, even for the same principal. */
  accountRevision: string | number
  onOpenThread: (channelId: string, threadId: string) => void
  onUnauthorized?: () => void
  client?: HumanBoardClient
}

/** Remount across account changes to discard selections and pending UI state. */
export function HumanBoard(props: HumanBoardProps) {
  const key = JSON.stringify([
    props.tenant,
    props.identity.kind,
    props.identity.principal,
    props.accountRevision,
  ])
  return <Board key={key} {...props} />
}

function Board({
  tenant,
  identity,
  accountRevision,
  onOpenThread,
  onUnauthorized,
  client,
}: HumanBoardProps) {
  const api = useMemo(() => client ?? createHostedClient(), [client])
  const queryClient = useQueryClient()
  const base = [
    "human-board",
    tenant,
    identity.kind,
    identity.principal,
    accountRevision,
  ] as const
  const channels = useQuery({
    queryKey: [...base, "channels"],
    queryFn: ({ signal }) => api.channels(tenant, signal),
    retry: false,
    refetchInterval: 3000,
  })
  const availableChannels =
    channels.isSuccess && !channels.isError
      ? channels.data
      : []
  const taskQueries = useQueries({
    queries: availableChannels.map((channel) => ({
      queryKey: [...base, "channel", channel.id, "tasks"],
      queryFn: ({ signal }: { signal: AbortSignal }) =>
        api.tasks(tenant, channel.id, signal),
      retry: false,
      refetchInterval: 3000,
    })),
  })
  const memberQueries = useQueries({
    queries: availableChannels.map((channel) => ({
      queryKey: [...base, "channel", channel.id, "members"],
      queryFn: ({ signal }: { signal: AbortSignal }) =>
        api.members(tenant, channel.id, signal),
      retry: false,
      refetchInterval: 3000,
    })),
  })
  const [selection, setSelection] = useState<{
    channel: HostedChannel
    task: HostedTask
  } | null>(null)
  const [pending, setPending] = useState(false)
  const [reviewError, setReviewError] = useState<string | null>(null)
  const controller = useRef<AbortController | null>(null)
  useEffect(
    () => () => {
      controller.current?.abort()
    },
    []
  )
  const unauthorized =
    (channels.error instanceof HostedError && channels.error.status === 401) ||
    [...taskQueries, ...memberQueries].some(
      (q) => q.error instanceof HostedError && q.error.status === 401
    )
  useEffect(() => {
    if (unauthorized) onUnauthorized?.()
  }, [unauthorized, onUnauthorized])

  const selectedIndex = availableChannels.findIndex(
    (channel) => channel.id === selection?.channel.id
  )
  const selectedMembers = memberQueries[selectedIndex]
  const selectedTasks = taskQueries[selectedIndex]
  const current = selectedTasks?.data?.find(
    (task) => task.threadId === selection?.task.threadId
  )
  const displayReview =
    selection &&
    selectedMembers?.isSuccess &&
    !selectedMembers.isError &&
    canReview(identity, selectedMembers.data) &&
    selectedTasks?.isSuccess &&
    !selectedTasks.isError &&
    current &&
    current.state === "awaiting_review" &&
    current.resultDigest &&
    current.revision === selection.task.revision &&
    current.resultDigest === selection.task.resultDigest
      ? current
      : null
  const currentReview = displayReview

  async function decide(approve: boolean) {
    if (!selection || !currentReview || pending) return
    const current = currentReview
    if (!current.resultDigest) return
    const abort = new AbortController()
    controller.current = abort
    setPending(true)
    setReviewError(null)
    let attempted = false
    let storage: string | null = null; let key: string | null = null
    try {
      const [freshChannels, freshMembers, freshTasks] = await Promise.all([channels.refetch({cancelRefetch:false}), selectedMembers.refetch({cancelRefetch:false}), selectedTasks.refetch({cancelRefetch:false})])
      const latest = freshTasks.data?.find(task => task.threadId === current.threadId)
      if (abort.signal.aborted || freshChannels.isError || freshMembers.isError || freshTasks.isError || !freshChannels.data?.some(c => c.id === selection.channel.id) || !freshMembers.data || !canReview(identity, freshMembers.data) || !latest || latest.state !== 'awaiting_review' || latest.revision !== current.revision || latest.resultDigest !== current.resultDigest) throw new Error('Review changed')
      storage = await pendingStorageKey({account:identity.principal,tenant,principal:identity.principal,channel:selection.channel.id,agent:`task-review:${current.threadId}`})
      if (abort.signal.aborted) return
      if (readPending(localStorage,storage)) throw new Error('Review awaiting confirmation')
      key = crypto.randomUUID(); writePending(localStorage,storage,key)
      attempted = true
      await api.review(
        tenant,
        current.threadId,
        current.revision,
        current.resultDigest,
        approve,
        abort.signal
      )
      if (!abort.signal.aborted) { clearPending(localStorage,storage,key); setSelection(null) }
    } catch (error) {
      if (!abort.signal.aborted) {
        if (attempted && storage && key && error instanceof HostedError && error.status && error.status < 500) clearPending(localStorage,storage,key)
        setSelection(null)
        setReviewError(
          error instanceof HostedError && error.status === 409
            ? "The result changed. Review the latest result."
            : "Review could not be confirmed. Refresh before trying again."
        )
        if (error instanceof HostedError && error.status === 401)
          onUnauthorized?.()
      }
    } finally {
      if (!abort.signal.aborted) {
        setPending(false)
        controller.current = null
        if (attempted) await queryClient.invalidateQueries({
          queryKey: [...base, "channel", selection.channel.id],
        })
      }
    }
  }

  return (
    <section className="flex flex-col gap-4" aria-label="Human board">
      {channels.isLoading && (
        <div role="status" aria-label="Loading channels">
          <Skeleton className="h-10 w-full" />
        </div>
      )}
      {channels.isError && (
        <Alert variant="destructive">
          <AlertTitle>Channels unavailable</AlertTitle>
          <AlertDescription>
            <Button
              variant="outline"
              size="sm"
              onClick={() => void channels.refetch()}
            >
              Retry
            </Button>
          </AlertDescription>
        </Alert>
      )}
      {pending && <div role="status">Verifying…</div>}
      {reviewError && (
        <Alert variant="destructive">
          <AlertTitle>{reviewError}</AlertTitle>
        </Alert>
      )}
      {!channels.isFetching &&
        !channels.isError &&
        availableChannels.length === 0 && (
          <Empty>
            <EmptyHeader>
              <EmptyTitle>No channels</EmptyTitle>
            </EmptyHeader>
          </Empty>
        )}
      {availableChannels.map((channel, index) => {
        const tasks = taskQueries[index]
        const members = memberQueries[index]
        const loading =
          tasks?.isFetching || members?.isFetching || !tasks || !members
        const failed = tasks?.isError || members?.isError
        const items =
          !failed && tasks?.isSuccess && members?.isSuccess
            ? reviewableTasks(tasks.data)
            : []
        return (
          <section
            key={channel.id}
            aria-label={channel.name}
            className="flex flex-col gap-3"
          >
            <h2>{channel.name}</h2>
            {loading && (!tasks?.data || !members?.data) && (
              <div role="status" aria-label={`Loading ${channel.name}`}>
                <Skeleton className="h-10 w-full" />
              </div>
            )}
            {!loading && failed && (
              <Alert variant="destructive">
                <AlertTitle>Unavailable</AlertTitle>
                <AlertDescription>
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() => {
                      void tasks?.refetch()
                      void members?.refetch()
                    }}
                  >
                    Retry
                  </Button>
                </AlertDescription>
              </Alert>
            )}
            {!failed && tasks?.isSuccess && members?.isSuccess && items.length === 0 && (
              <Empty>
                <EmptyHeader>
                  <EmptyTitle>No task reviews</EmptyTitle>
                </EmptyHeader>
              </Empty>
            )}
            {!failed && members?.isSuccess && identity.kind === 'user' && (() => {
              const member = members.data.find(m => m.kind === 'user' && m.actorId === identity.principal && m.ownerPrincipalId === identity.principal)
              const role = member && (member.role === 'owner' || member.role === 'reviewer' || member.role === 'member') ? member.role : null
              const authorize = async (signal: AbortSignal, reviewers: boolean) => {
                const [freshChannels, freshMembers] = await Promise.all([channels.refetch({cancelRefetch:false}), members.refetch({cancelRefetch:false})])
                return !signal.aborted && !freshChannels.isError && !freshMembers.isError && !!freshChannels.data?.some(c => c.id === channel.id) && !!freshMembers.data && (reviewers ? canReview(identity, freshMembers.data) : freshMembers.data.some(m => m.kind === 'user' && m.actorId === identity.principal && m.ownerPrincipalId === identity.principal && ['owner','reviewer','member'].includes(m.role)))
              }
              return role ? <><HumanRequests tenantId={tenant} channelId={channel.id} principal={identity.principal} accountRevision={accountRevision} identityKind="user" role={role} suspended={channels.isFetching || Boolean(members.isFetching) || Boolean(tasks?.isFetching)} authorizeAction={authorize} onOpenThread={onOpenThread} onUnauthorized={onUnauthorized} /><NativeHumanBoard tenant={tenant} channel={channel.id} principal={identity.principal} accountRevision={accountRevision} authorize={signal => authorize(signal, false)} /></> : null
            })()}
            {items.map((task) => (
              <Card key={task.threadId}>
                <CardHeader>
                  <CardTitle>{task.objective}</CardTitle>
                </CardHeader>
                <CardFooter className="flex gap-2">
                  <Button
                    variant="outline"
                    onClick={() => onOpenThread(channel.id, task.threadId)}
                  >
                    Open thread
                  </Button>
                  {!failed && members?.isSuccess && canReview(identity, members.data) && (
                    <Button
                      onClick={() => {
                        setReviewError(null)
                        setSelection({ channel, task })
                      }}
                    >
                      Review
                    </Button>
                  )}
                </CardFooter>
              </Card>
            ))}
          </section>
        )
      })}
      <Dialog
        open={selection !== null && displayReview !== null}
        onOpenChange={(open) => {
          if (!open && !pending) setSelection(null)
        }}
      >
        {displayReview && (
          <DialogContent>
            <DialogHeader>
              <DialogTitle>{selection?.task.objective}</DialogTitle>
              <DialogDescription>{selection?.channel.name}</DialogDescription>
            </DialogHeader>
            <Card>
              <CardContent className="whitespace-pre-wrap">
                {displayReview?.result}
              </CardContent>
            </Card>
            {displayReview.author && <p className="text-xs">Author · {displayReview.author}</p>}
            {displayReview.attempts?.map(attempt => <p key={attempt.operationId} className="text-xs">{attempt.nodeId} · {attempt.sessionRef} · {attempt.state}{attempt.dispatcher ? ` · ${attempt.dispatcher}` : ''}</p>)}
            {displayReview.reviews?.map(review => <p key={review.id} className="text-xs">{review.reviewer} · {review.approved ? 'Approved' : 'Rejected'} · r{review.revision}</p>)}
            <DialogFooter>
              <Button
                variant="outline"
                disabled={pending || !displayReview}
                onClick={() => void decide(false)}
              >
                Reject
              </Button>
              <Button
                disabled={pending || !displayReview}
                onClick={() => void decide(true)}
              >
                Approve
              </Button>
            </DialogFooter>
          </DialogContent>
        )}
      </Dialog>
    </section>
  )
}
