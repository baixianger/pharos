import { describe, expect, it } from "vitest"
import { canReview, reviewableTasks } from "./human-board"
import type { ChannelMember, HostedTask } from "./hosted-collaboration"

const member = (
  kind: "user" | "agent",
  role: string,
  actorId = "person"
): ChannelMember => ({
  kind,
  actorId,
  ownerPrincipalId: "person",
  sessionRef: null,
  role,
})
const task: HostedTask = {
  threadId: "t",
  objective: "Review",
  state: "awaiting_review",
  revision: 1,
  result: "answer",
  resultDigest: "a".repeat(64),
  reviewPolicy: "required",
}
describe("human review policy", () => {
  it("requires the current human user and owner or reviewer role", () => {
    expect(
      canReview({ kind: "user", principal: "person" }, [
        member("user", "owner"),
      ])
    ).toBe(true)
    expect(
      canReview({ kind: "user", principal: "person" }, [
        member("user", "reviewer"),
      ])
    ).toBe(true)
    expect(
      canReview({ kind: "user", principal: "person" }, [
        member("agent", "reviewer"),
      ])
    ).toBe(false)
    expect(
      canReview({ kind: "agent", principal: "person" }, [
        member("user", "owner"),
      ])
    ).toBe(false)
    expect(
      canReview({ kind: "user", principal: "person" }, [
        member("user", "member"),
      ])
    ).toBe(false)
    expect(
      canReview({ kind: "user", principal: "person" }, [
        member("user", "reviewer", "other"),
      ])
    ).toBe(false)
  })
  it("only offers a result with its matching digest for review", () => {
    expect(
      reviewableTasks([
        task,
        { ...task, threadId: "x", state: "ready" },
        { ...task, threadId: "y", result: null, resultDigest: null },
      ])
    ).toEqual([task])
  })
})
