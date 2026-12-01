import { hostedTaskCategory } from "./hosted-collaboration"
import type { ChannelMember, HostedTask, createHostedClient } from "./hosted-collaboration"

export type HumanBoardClient = Pick<
  ReturnType<typeof createHostedClient>,
  "channels" | "members" | "tasks" | "review"
>
export type HumanBoardIdentity = { principal: string; kind: "user" | "agent" }

/** This is a presentation gate; the server remains the authorization boundary. */
export function canReview(
  identity: HumanBoardIdentity,
  members: ChannelMember[]
): boolean {
  return (
    identity.kind === "user" &&
    members.some(
      (member) =>
        member.kind === "user" &&
        member.actorId === identity.principal &&
        member.ownerPrincipalId === identity.principal &&
        (member.role === "owner" || member.role === "reviewer")
    )
  )
}

export function reviewableTasks(tasks: HostedTask[]): HostedTask[] {
  return tasks.filter(
    (task) =>
      hostedTaskCategory(task.state) === "review" &&
      task.result !== null &&
      task.resultDigest !== null
  )
}
