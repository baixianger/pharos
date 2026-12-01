// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest"
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react"
import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { HumanBoard } from "./human-board"
import {
  HostedError,
  type ChannelMember,
  type HostedTask,
} from "@/data/hosted-collaboration"
import type { HumanBoardClient } from "@/data/human-board"

const member = (
  role: string,
  kind: "user" | "agent" = "user"
): ChannelMember => ({
  kind,
  role,
  actorId: "u",
  ownerPrincipalId: "u",
  sessionRef: null,
})
const task = (objective: string, revision = 1): HostedTask => ({
  threadId: "thread",
  objective,
  state: "awaiting_review",
  revision,
  result: `Result ${revision}`,
  resultDigest: String(revision).repeat(64),
  reviewPolicy: "required",
})
function mockClient(): HumanBoardClient {
  return {
    channels: vi.fn(async () => [
      { id: "a", name: "Alpha" },
      { id: "b", name: "Beta" },
    ]),
    members: vi.fn(async (_tenant, channel) => [
      member(channel === "a" ? "reviewer" : "member"),
    ]),
    tasks: vi.fn(async (_tenant, channel) =>
      channel === "a" ? [task("First")] : [task("Second")]
    ),
    review: vi.fn(async () => {}),
  }
}
function mount(client: HumanBoardClient, tenant = "t", open = vi.fn()) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const view = render(
    <QueryClientProvider client={qc}>
      <HumanBoard
        tenant={tenant}
        identity={{ kind: "user", principal: "u" }}
        accountRevision={1}
        client={client}
        onOpenThread={open}
      />
    </QueryClientProvider>
  )
  return { ...view, qc, open }
}
afterEach(() => {
  cleanup()
  localStorage.clear()
  vi.restoreAllMocks()
})

describe("human board", () => {
  it("shows a new review while the board remains open", async () => {
    const client = mockClient()
    client.channels = vi.fn(async () => [{ id: "a", name: "Alpha" }])
    let reads = 0
    client.tasks = vi.fn(async () => ++reads === 1 ? [] : [task("New review")])
    mount(client)
    await screen.findByText("No task reviews")
    expect(await screen.findByText("New review", {}, { timeout: 5000 })).toBeTruthy()
    expect(client.tasks).toHaveBeenCalledTimes(2)
  })

  it("aggregates channels, opens thread and gates review to human owner or reviewer", async () => {
    const client = mockClient()
    const { open } = mount(client)
    const first = await screen.findByRole("region", { name: "Alpha" })
    const second = await screen.findByRole("region", { name: "Beta" })
    await within(first).findByText("First")
    await within(second).findByText("Second")
    expect(within(first).getByRole("button", { name: "Review" })).toBeTruthy()
    expect(within(second).queryByRole("button", { name: "Review" })).toBeNull()
    fireEvent.click(within(first).getByRole("button", { name: "Open thread" }))
    expect(open).toHaveBeenCalledWith("a", "thread")
    fireEvent.click(within(first).getByRole("button", { name: "Review" }))
    expect(await screen.findByText("Result 1")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Approve" }))
    await waitFor(() =>
      expect(client.review).toHaveBeenCalledWith(
        "t",
        "thread",
        1,
        "1".repeat(64),
        true,
        expect.any(AbortSignal)
      )
    )
  })
  it("separates channel failures from empty results and never claims complete while loading", async () => {
    const client = mockClient()
    let finish!: (items: HostedTask[]) => void
    client.tasks = vi.fn(async (_t, c) =>
      c === "a"
        ? new Promise<HostedTask[]>((resolve) => {
            finish = resolve
          })
        : Promise.reject(new HostedError("offline"))
    )
    mount(client)
    expect(
      await screen.findByRole("status", { name: "Loading Alpha" })
    ).toBeTruthy()
    expect(
      await within(screen.getByRole("region", { name: "Beta" })).findByText(
        "Unavailable"
      )
    ).toBeTruthy()
    expect(screen.queryByText("No task reviews")).toBeNull()
    finish([])
    expect(await screen.findByText("No task reviews")).toBeTruthy()
    expect(
      within(screen.getByRole("region", { name: "Beta" })).getByText(
        "Unavailable"
      )
    ).toBeTruthy()
  })
  it("denies agent reviewer and refreshes on conflict without retrying approval", async () => {
    const client = mockClient()
    client.members = vi.fn(async () => [member("reviewer", "agent")])
    const { unmount } = mount(client)
    await screen.findByText("First")
    expect(screen.queryByRole("button", { name: "Review" })).toBeNull()
    unmount()
    const fresh = mockClient()
    fresh.review = vi.fn(async () => {
      throw new HostedError("conflict", 409)
    })
    mount(fresh)
    await screen.findByText("First")
    fireEvent.click(screen.getByRole("button", { name: "Review" }))
    fireEvent.click(await screen.findByRole("button", { name: "Approve" }))
    expect(
      await screen.findByText("The result changed. Review the latest result.")
    ).toBeTruthy()
    expect(fresh.review).toHaveBeenCalledTimes(1)
  })
  it("disables an open result during membership refresh and hides it after access is lost", async () => {
    const client = mockClient()
    let rejectRefresh!: (error: Error) => void
    let reads = 0
    client.members = vi.fn(async (_tenant, channel) => {
      if (channel !== "a") return [member("member")]
      reads++
      return reads === 1
        ? [member("reviewer")]
        : new Promise<ChannelMember[]>((_, reject) => {
            rejectRefresh = reject
          })
    })
    const { qc } = mount(client)
    await screen.findByText("First")
    fireEvent.click(screen.getByRole("button", { name: "Review" }))
    expect(await screen.findByText("Result 1")).toBeTruthy()
    void qc.invalidateQueries({
      queryKey: ["human-board", "t", "user", "u", 1, "channel", "a", "members"],
    })
    await waitFor(() => expect(rejectRefresh).toBeTypeOf("function"))
    fireEvent.click(screen.getByRole("button", { name: "Approve" }))
    expect(screen.getByText("Result 1")).toBeTruthy()
    expect(client.review).not.toHaveBeenCalled()
    rejectRefresh(new HostedError("forbidden", 403))
    await waitFor(() =>
      expect(
        within(screen.getByRole("region", { name: "Alpha" })).getByText(
          "Unavailable"
        )
      ).toBeTruthy()
    )
    expect(screen.queryByText("Result 1")).toBeNull()
    expect(screen.queryByRole("button", { name: "Approve" })).toBeNull()
    expect(client.review).not.toHaveBeenCalled()
  })
  it("hides an open result when the task revision changes", async () => {
    const client = mockClient()
    let reads = 0
    client.tasks = vi.fn(async (_tenant, channel) =>
      channel === "a" ? [task("First", ++reads)] : [task("Second")]
    )
    const { qc } = mount(client)
    await screen.findByText("First")
    fireEvent.click(screen.getByRole("button", { name: "Review" }))
    expect(await screen.findByText("Result 1")).toBeTruthy()
    await qc.invalidateQueries({
      queryKey: ["human-board", "t", "user", "u", 1, "channel", "a", "tasks"],
    })
    await waitFor(() => expect(screen.queryByText("Result 1")).toBeNull())
    expect(screen.queryByRole("button", { name: "Approve" })).toBeNull()
    expect(client.review).not.toHaveBeenCalled()
  })
  it("does not display a late response from the previous tenant", async () => {
    const client = mockClient()
    let finish!: (items: HostedTask[]) => void
    client.channels = vi.fn(async () => [{ id: "a", name: "Alpha" }])
    client.tasks = vi.fn(async (tenant) =>
      tenant === "old"
        ? new Promise<HostedTask[]>((resolve) => {
            finish = resolve
          })
        : [task("New tenant")]
    )
    const { rerender, qc } = mount(client, "old")
    await screen.findByRole("status", { name: "Loading Alpha" })
    rerender(
      <QueryClientProvider client={qc}>
        <HumanBoard
          tenant="new"
          identity={{ kind: "user", principal: "u" }}
          accountRevision={1}
          client={client}
          onOpenThread={() => {}}
        />
      </QueryClientProvider>
    )
    await screen.findByText("New tenant")
    finish([task("Old tenant")])
    await waitFor(() => expect(screen.queryByText("Old tenant")).toBeNull())
  })
})
it('keeps evidence mounted while channels refresh, disables actions, and hides it on revoked membership',async()=>{
 const client=mockClient();client.channels=vi.fn().mockResolvedValueOnce([{id:'a',name:'Alpha'}]);let finishChannels!:(v:{id:string;name:string}[])=>void;vi.mocked(client.channels).mockImplementationOnce(()=>new Promise(resolve=>{finishChannels=resolve}));let members=0;client.members=vi.fn(async()=>++members===1?[member('reviewer')]:[])
 const evidence={id:'r',channelId:'a',threadId:'th',kind:'approval',question:'Evidence',options:[{id:'approve',label:'Approve'},{id:'reject',label:'Reject'}],eligible:'reviewers',expiresAt:null,revision:1,state:'pending',delivery:null,sourceKind:'product_feedback_evidence',sourceId:'s',sourceRevision:'v1',sourceHash:'a'.repeat(64)}
 vi.spyOn(globalThis,'fetch').mockImplementation(async()=>new Response(JSON.stringify({requests:[evidence]})))
 const {qc}=mount(client);const review=await screen.findByRole('button',{name:'Review evidence'});void qc.invalidateQueries({queryKey:['human-board','t','user','u',1,'channels']});await waitFor(()=>expect(client.channels).toHaveBeenCalledTimes(2));expect((review as HTMLButtonElement).matches(':disabled')).toBe(false);expect(screen.getByRole('button',{name:'Review evidence'})).toBe(review);finishChannels([{id:'a',name:'Alpha'}]);await waitFor(()=>expect((review as HTMLButtonElement).matches(':disabled')).toBe(false));await qc.invalidateQueries({queryKey:['human-board','t','user','u',1,'channel','a','members']});await waitFor(()=>expect(screen.queryByRole('button',{name:'Review evidence'})).toBeNull())
})
it('preserves an opened evidence preview during background channel and membership refresh',async()=>{
 const client=mockClient();client.channels=vi.fn().mockResolvedValue([{id:'a',name:'Alpha'}]);let finish!:(v:ChannelMember[])=>void;client.members=vi.fn().mockResolvedValueOnce([member('reviewer')]).mockImplementationOnce(()=>new Promise(resolve=>{finish=resolve}));client.tasks=vi.fn().mockResolvedValue([])
 const sourceHash='a'.repeat(64),row={id:'r',channelId:'a',threadId:'th',kind:'approval',question:'Evidence',options:[{id:'approve',label:'Approve'},{id:'reject',label:'Reject'}],eligible:'reviewers',expiresAt:null,revision:1,state:'pending',delivery:null,sourceKind:'product_feedback_evidence',sourceId:'s',sourceRevision:'3',sourceHash};const evidence={kind:'release',releaseVersion:'1.2.3',commitSha:'d'.repeat(40),taskRevision:3,taskResultDigest:'b'.repeat(64),releaseReference:null,artifactHash:'sha256:'+'c'.repeat(64),sourceHash,sourceRevision:'3',initiatorPrincipalId:'u',initiatorMembershipId:'m'}
 vi.spyOn(globalThis,'fetch').mockImplementation(async input=>new Response(JSON.stringify(String(input).includes('evidence-requests')?{evidence}:{requests:[row]})))
 const {qc}=mount(client);fireEvent.click(await screen.findByRole('button',{name:'Review evidence'}));await screen.findByText('release · 1.2.3');const confirm=screen.getByRole('button',{name:'Confirm review'});void qc.invalidateQueries({queryKey:['human-board','t','user','u',1,'channel','a','members']});await waitFor(()=>expect(client.members).toHaveBeenCalledTimes(2));expect((confirm as HTMLButtonElement).matches(':disabled')).toBe(false);expect(screen.getByText('release · 1.2.3')).toBeTruthy();expect(screen.getByRole('button',{name:'Confirm review'})).toBe(confirm);finish([member('reviewer')]);await waitFor(()=>expect((confirm as HTMLButtonElement).matches(':disabled')).toBe(false));expect(screen.getByText('release · 1.2.3')).toBeTruthy()
})
it('allows a pointer click on read-only preview across focus refetch while blocking confirmation',async()=>{
 const client=mockClient();client.channels=vi.fn().mockResolvedValue([{id:'a',name:'Alpha'}]);let finish!:(v:ChannelMember[])=>void;client.members=vi.fn().mockResolvedValueOnce([member('reviewer')]).mockImplementationOnce(()=>new Promise(resolve=>{finish=resolve}));client.tasks=vi.fn().mockResolvedValue([])
 const sourceHash='a'.repeat(64),row={id:'r',channelId:'a',threadId:'th',kind:'approval',question:'Evidence',options:[{id:'approve',label:'Approve'},{id:'reject',label:'Reject'}],eligible:'reviewers',expiresAt:null,revision:1,state:'pending',delivery:null,sourceKind:'product_feedback_evidence',sourceId:'s',sourceRevision:'3',sourceHash};const evidence={kind:'release',releaseVersion:'1.2.3',commitSha:'d'.repeat(40),taskRevision:3,taskResultDigest:'b'.repeat(64),releaseReference:null,artifactHash:'sha256:'+'c'.repeat(64),sourceHash,sourceRevision:'3',initiatorPrincipalId:'u',initiatorMembershipId:'m'}
 const fetcher=vi.spyOn(globalThis,'fetch').mockImplementation(async input=>new Response(JSON.stringify(String(input).includes('evidence-requests')?{evidence}:{requests:[row]})))
 const {qc}=mount(client);const button=await screen.findByRole('button',{name:'Review evidence'});fireEvent.pointerDown(button);void qc.invalidateQueries({queryKey:['human-board','t','user','u',1,'channel','a','members']});await waitFor(()=>expect(client.members).toHaveBeenCalledTimes(2));expect((button as HTMLButtonElement).disabled).toBe(false);fireEvent.click(button);await screen.findByText('release · 1.2.3');expect((screen.getByRole('button',{name:'Confirm review'}) as HTMLButtonElement).disabled).toBe(false);expect(fetcher.mock.calls.filter(([u])=>String(u).includes('/view'))).toHaveLength(0);finish([member('reviewer')]);await waitFor(()=>expect((screen.getByRole('button',{name:'Confirm review'}) as HTMLButtonElement).disabled).toBe(false))
})
it('retains confirm intent across a focus membership refresh and posts one view after fresh checks',async()=>{
 const client=mockClient();client.channels=vi.fn().mockResolvedValue([{id:'a',name:'Alpha'}]);let finish!:(v:ChannelMember[])=>void;client.members=vi.fn().mockResolvedValueOnce([member('reviewer')]).mockImplementationOnce(()=>new Promise(resolve=>{finish=resolve}));client.tasks=vi.fn().mockResolvedValue([])
 const sourceHash='a'.repeat(64),row={id:'r',channelId:'a',threadId:'th',kind:'approval',question:'Evidence',options:[{id:'approve',label:'Approve'},{id:'reject',label:'Reject'}],eligible:'reviewers',expiresAt:null,revision:1,state:'pending',delivery:null,sourceKind:'product_feedback_evidence',sourceId:'s',sourceRevision:'3',sourceHash};const evidence={kind:'release',releaseVersion:'1.2.3',commitSha:'d'.repeat(40),taskRevision:3,taskResultDigest:'b'.repeat(64),releaseReference:null,artifactHash:'sha256:'+'c'.repeat(64),sourceHash,sourceRevision:'3',initiatorPrincipalId:'u',initiatorMembershipId:'m'}
 const fetcher=vi.spyOn(globalThis,'fetch').mockImplementation(async input=>new Response(JSON.stringify(String(input).includes('evidence-requests')?{evidence}:{requests:[row]})))
 const {qc}=mount(client);fireEvent.click(await screen.findByRole('button',{name:'Review evidence'}));await screen.findByText('release · 1.2.3');const button=screen.getByRole('button',{name:'Confirm review'});fireEvent.pointerDown(button);void qc.invalidateQueries({queryKey:['human-board','t','user','u',1,'channel','a','members']});await waitFor(()=>expect(client.members).toHaveBeenCalledTimes(2));fireEvent.click(button);expect(fetcher.mock.calls.filter(([u])=>String(u).endsWith('/view'))).toHaveLength(0);finish([member('reviewer')]);await screen.findByRole('button',{name:'Approve evidence'});expect(fetcher.mock.calls.filter(([u])=>String(u).endsWith('/view'))).toHaveLength(1)
})
it('retains a task approval click during focus refresh and sends only after current membership and task checks',async()=>{
 const client=mockClient();let finish!:(v:ChannelMember[])=>void;let calls=0;client.members=vi.fn(async(_t,c)=>c==='a'?(++calls===1?[member('reviewer')]:new Promise<ChannelMember[]>(resolve=>{finish=resolve})):[member('member')]);const {qc}=mount(client);await screen.findByText('First');fireEvent.click(screen.getByRole('button',{name:'Review'}));await screen.findByText('Result 1');const approve=screen.getByRole('button',{name:'Approve'});fireEvent.pointerDown(approve);void qc.invalidateQueries({queryKey:['human-board','t','user','u',1,'channel','a','members']});await waitFor(()=>expect(finish).toBeTypeOf('function'));fireEvent.click(approve);expect(client.review).not.toHaveBeenCalled();finish([member('reviewer')]);await waitFor(()=>expect(client.review).toHaveBeenCalledTimes(1))
})
