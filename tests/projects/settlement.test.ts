import { expect, test } from "bun:test"
import { mkdir, mkdtemp, realpath, rename, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { Inbox } from "../../src/inbox/application"
import type { Message, MessageRecord, RecordStore } from "../../src/inbox/model"
import { Replies } from "../../src/replies/service"
import { projectSettlement, settlementAsk } from "../../src/projects/settlement"
import { inspectSettlementProject, projectSource, type ProjectReader } from "../../src/projects/source"
import { projectWorkStore, workStatus } from "../../src/projects/work"
import type { Connection } from "../../src/inbox/client"

const owner = "local-user", captain = "ses_captain", path = "projects/example"
const envelope = (data: unknown) => ({ version: 1, ok: true, data })
const signal = new AbortController().signal

async function fixture() {
  const root = await realpath(await mkdtemp(join(tmpdir(), "inbox-settlement-")))
  const stateDir = join(root, "state"), note = join(root, path, "README.md")
  const project = {
    path, name: "Example", status: "in-progress", notePath: `${path}/README.md`,
    sessions: [{ id: captain, title: "Captain" }], tasks: [],
    taskCounts: { open: 0, closed: 0, in_progress: 0 },
  }
  const read: ProjectReader = async (directory, args) => {
    if (args[0] === "root") return envelope({ root, storage: "files" })
    if (args[0] === "list") return envelope({ projects: [project] })
    if (directory !== join(root, path)) throw Error("Unexpected project directory")
    return envelope({ project })
  }
  await mkdir(join(root, path), { recursive: true })
  await writeFile(note, "# Synthetic project")
  const records = new Map<string, MessageRecord>()
  let losePublish = false
  const store: RecordStore = {
    async get(id) { return records.get(id) },
    async set(record) {
      if (losePublish) { losePublish = false; throw Error("storage unavailable") }
      records.set(record.messageID, structuredClone(record))
    },
    async *all() { yield* records.values() },
  }
  const inbox = () => new Inbox(store, async () => ({
    title: "Captain", projects: [], projectStatus: "ok", sessionStatus: "known",
  }))
  const admission = { current: "admitted" as "admitted" | "pending" | "undeliverable" }
  const reply = (id: string, choice: string | null, author = owner, kind = "answer" as "answer" | "followup") =>
    new Replies(inbox(), async () => admission.current).submit(id, author, {
      kind, text: kind === "followup" || !choice ? "Yes, it is done" : "", choice: kind === "answer" ? choice : undefined,
      requestID: crypto.randomUUID(),
    }, signal)
  const invoke = (input: Parameters<typeof projectSettlement>[4], sid = captain, workspace = root) =>
    projectSettlement(inbox(), workspace, sid, owner, input, (r, p, s) => inspectSettlementProject(r, p, s, read), stateDir)
  const ask = (requestID: string, checked = "The test passed.", recommend = "done" as "done" | "not_yet" | "dropped") =>
    invoke({ action: "ask", path, requestID, work: "Build report", recommend, recommendation: "Not yet was considered; confirm the checked result.", doneWhen: "The test passes.",
      checked, notChecked: "Live rollout." }) as Promise<Message>
  const apply = (messageID: string, sid?: string, workspace?: string) =>
    invoke({ action: "apply", messageID }, sid, workspace)
  const connection = { directory: root, client: { rpc: () => ({ projectRoot: async () => ({ root }) }) } }
  const source = projectSource(async () => connection as unknown as Connection, read, undefined, undefined,
    { workStateDirectory: stateDir })
  return {
    root, path, note, project, inbox, admission, reply, ask, apply, source,
    losePublish: () => { losePublish = true },
    state: () => workStatus(projectWorkStore(root, stateDir).all().get(path), project.status),
    cleanup: () => rm(root, { force: true, recursive: true }),
  }
}

test("publishes an ordinary async decision and applies only after native admission", async () => {
  const f = await fixture()
  try {
    const message = await f.ask("first")
    expect(message).toMatchObject({
      body: "Build report — is it done?", priority: "async",
      card: { kind: "decision", recommendation: "Yes, it is done — Not yet was considered; confirm the checked result.", choices: [
        { label: "Yes, it is done", consequence: "The work moves to Done." },
        { label: "Not yet", consequence: "Say what is missing in the note. The work stays active." },
        { label: "Drop it", consequence: "The work moves to Dropped. You can bring it back in Projects." },
      ] },
    })
    expect(JSON.stringify(message.card)).toContain("The agreed result for Build report: The test passes.")
    expect(JSON.stringify(message.card)).toContain("Not checked: Live rollout.")
    expect(JSON.stringify(message.card)).not.toContain(path)
    expect(message).not.toHaveProperty("projectSettlement")
    expect(await f.ask("first")).toEqual(message)
    await expect(f.ask("first", undefined, "not_yet")).rejects.toThrow("different content")
    await expect(f.ask("first", "Different evidence")).rejects.toThrow("different content")
    await expect(f.inbox().update(captain, message.messageID, { body: "Changed?" })).rejects.toThrow("fresh one")
    f.admission.current = "pending"
    expect((await f.reply(message.messageID, "Yes, it is done")).status).toBe("pending")
    expect(await f.apply(message.messageID)).toEqual({ status: "awaiting_owner" })
    expect(f.state()).toBe("active")
    await new Replies(f.inbox(), async () => "admitted").recover(signal)
    expect(await f.apply(message.messageID)).toEqual({ status: "processed", outcome: "done", replayed: false })
    expect((await f.source.preview!())[0]?.workState).toBe("done")
  } finally { await f.cleanup() }
})

test("the agent tool requires a supported explicit recommendation", () => {
  const input = {
    path, requestID: "choose", work: "Build report", doneWhen: "Totals match.",
    recommendation: "Tests are incomplete.", checked: "Unit tests.", notChecked: "Integration tests.",
  }
  expect(settlementAsk.safeParse(input).success).toBe(false)
  expect(settlementAsk.safeParse({ ...input, recommend: "maybe" }).success).toBe(false)
  for (const recommend of ["done", "not_yet", "dropped"])
    expect(settlementAsk.safeParse({ ...input, recommend }).success).toBe(true)
})

test("Drop and Not yet have distinct effects; two applies and a reopen cannot replay a transition", async () => {
  const f = await fixture()
  try {
    const wait = await f.ask("wait")
    await f.reply(wait.messageID, "Not yet")
    expect(await f.apply(wait.messageID)).toMatchObject({ outcome: "not_yet", replayed: false })
    expect(f.state()).toBe("active")
    const drop = await f.ask("drop")
    await f.reply(drop.messageID, "Drop it")
    const results = await Promise.all([f.apply(drop.messageID), f.apply(drop.messageID)])
    expect(results).toEqual(expect.arrayContaining([
      { status: "processed", outcome: "dropped", replayed: false },
      { status: "processed", outcome: "dropped", replayed: true },
    ]))
    expect(f.state()).toBe("dropped")
    await f.source.changeWork!({ path, expected: "dropped", action: "resume", confirmed: true })
    expect(await f.apply(drop.messageID)).toMatchObject({ outcome: "dropped", replayed: true })
    expect(await f.apply(wait.messageID)).toMatchObject({ outcome: "not_yet", replayed: true })
    expect(f.state()).toBe("active")
  } finally { await f.cleanup() }
})

test("does not accept lookalike cards, another session, another author, or free text", async () => {
  const f = await fixture()
  try {
    const request = await f.ask("right")
    const copy = await f.inbox().publish(captain, {
      requestID: "lookalike", body: request.body, card: request.card, priority: "async",
    })
    await f.reply(copy.messageID, "Yes, it is done")
    await expect(f.apply(copy.messageID)).rejects.toThrow("Unknown project decision")
    await expect(f.apply(request.messageID, "ses_other")).rejects.toThrow("Unknown project decision")
    const other = await realpath(await mkdtemp(join(tmpdir(), "inbox-other-workspace-")))
    try { await expect(f.apply(request.messageID, captain, other)).rejects.toThrow("another workspace") }
    finally { await rm(other, { recursive: true }) }
    await f.reply(request.messageID, "Yes, it is done", "other-author")
    await expect(f.apply(request.messageID)).rejects.toThrow("owner answer")
    const custom = await f.ask("custom")
    await f.reply(custom.messageID, null, owner, "followup")
    expect(await f.apply(custom.messageID)).toEqual({ status: "awaiting_owner" })
    await f.reply(custom.messageID, null)
    expect(await f.apply(custom.messageID)).toEqual({ status: "no_choice" })
    const withdrawn = await f.ask("withdrawn")
    await f.inbox().update(captain, withdrawn.messageID, { disposition: "expired" })
    await expect(f.apply(withdrawn.messageID)).rejects.toThrow("withdrawn")
    expect(f.state()).toBe("active")
  } finally { await f.cleanup() }
})

test("supersession, close/reopen, membership change and path replacement fence stale approvals", async () => {
  const f = await fixture()
  try {
    const old = await f.ask("old")
    const fresh = await f.ask("fresh")
    await f.ask("old") // Idempotent publication cannot make the old decision current.
    await f.reply(old.messageID, "Yes, it is done")
    await expect(f.apply(old.messageID)).rejects.toThrow("stale")
    await f.reply(fresh.messageID, "Yes, it is done")
    await f.source.changeWork!({ path, expected: "active", action: "settle", confirmed: true })
    await f.source.changeWork!({ path, expected: "done", action: "resume", confirmed: true })
    await expect(f.apply(fresh.messageID)).rejects.toThrow("stale")
    const moved = await f.ask("moved")
    await f.reply(moved.messageID, "Yes, it is done")
    f.project.sessions = []
    await expect(f.apply(moved.messageID)).rejects.toThrow("not a member")
    f.project.sessions = [{ id: captain, title: "Captain" }]
    await rename(join(f.root, path), join(f.root, "old"))
    await mkdir(join(f.root, path))
    await writeFile(f.note, "# Synthetic project")
    await expect(f.apply(moved.messageID)).rejects.toThrow("stale")
    expect(f.state()).toBe("active")
  } finally { await f.cleanup() }
})

test("a failed Inbox write cannot turn a superseded request into a fresh decision", async () => {
  const f = await fixture()
  try {
    f.losePublish()
    await expect(f.ask("interrupted")).rejects.toThrow("storage unavailable")
    const current = await f.ask("current")
    await expect(f.ask("interrupted")).rejects.toThrow("stale")
    await f.reply(current.messageID, "Yes, it is done")
    expect(await f.apply(current.messageID)).toMatchObject({ outcome: "done" })
  } finally { await f.cleanup() }
})
