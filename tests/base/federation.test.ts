import { expect, test } from "bun:test"
import { aggregateInbox, identity, parseIdentity, type InboxSource } from "../../src/federation/aggregate"
import type { Connection } from "../../src/inbox/client"
import type { Draft, HistoryRow, Row } from "../../src/inbox/model"
import { mkdtemp, mkdir, readdir, rm, writeFile } from "node:fs/promises"
import { join } from "node:path"
import { tmpdir } from "node:os"
import { annotationMarkdown } from "../../src/review/compose"
import { evidenceUnavailable } from "../../src/media/source"

const row: Row = {
  messageID: "same", sessionID: "same", threadID: "same", title: "Identical session",
  createdAt: 1, revision: 1, body: "Which option?", disposition: "open", priority: "blocking",
  projectStatus: "ok", sessionStatus: "known", projects: [],
  card: {kind: "checklist", brief: "Do it", steps: [{id: "same", label: "Verify"}]},
}
function host(id: string) {
  const calls: [string, ...unknown[]][] = []
  const drafts = new Map<string, Draft>()
  let triage: {source: "message" | "native"; id: string; revision: number; until: number | null}[] = []
  const listeners = new Set<() => void>()
  let online = true, discoveries = 0, closures = 0
  let rows: Row[] = [row]
  const view = {steps: [{id: "same", label: "Verify", state: "open" as const}]}
  const connection = {
    list: async () => { if (!online) throw Error("offline"); return structuredClone(rows) },
    history: async (id: string): Promise<HistoryRow[]> => {
      calls.push(["history", id])
      return [...structuredClone(rows), {...row, messageID: "activity", activity: {type: "reply", reply: {
        id: "same", author: "human", at: 2, revision: 1, wording: "yes", status: "admitted",
        kind: "answer", text: "yes", requestID: "same",
      }}}]
    },
    attribution: async () => row,
    unreadCounts: async () => { if (!online) throw Error("offline"); return {blockers: 2, others: 3} },
    markRead: async (...args: unknown[]) => { calls.push(["markRead", ...args]) },
    triageState: async () => { if (!online) throw Error("offline"); return structuredClone(triage) },
    setTriage: async (items: typeof triage, until: number | null | "restore") => {
      if (!online) throw Error("offline")
      calls.push(["setTriage", items, until])
      triage = until === "restore" ? [] : items.map(item => ({...item, until}))
    },
    getDraft: async (id: string) => { calls.push(["getDraft", id]); return drafts.get(id) },
    saveDraft: async (id: string, draft: Draft) => { calls.push(["saveDraft", id, draft]); drafts.set(id, draft) },
    discardDraft: async (id: string) => { calls.push(["discardDraft", id]); drafts.delete(id) },
    reply: async (...args: unknown[]) => { calls.push(["reply", ...args]); return {status: "admitted", id: "same"} },
    acknowledge: async (...args: unknown[]) => { calls.push(["acknowledge", ...args]) },
    getChecklist: async (...args: unknown[]) => { calls.push(["getChecklist", ...args]); return view },
    setChecklistStep: async (...args: unknown[]) => { calls.push(["setChecklistStep", ...args]); return view },
    sendChecklist: async (...args: unknown[]) => { calls.push(["sendChecklist", ...args]); return {status: "admitted", id: "same"} },
    watch: (fn: () => void) => { listeners.add(fn); return () => { listeners.delete(fn) } },
  } as unknown as Connection
  const source: InboxSource = {id, label: id, remote: id !== "local",
    discover: async () => { discoveries++; if (!online) throw Error("offline"); return connection },
    close: async () => { closures++ },
  }
  return {source, connection, calls, listeners, drafts,
    online(value: boolean) { online = value }, rows(value: Row[]) { rows = value },
    get discoveries() { return discoveries }, get closures() { return closures },
  }
}

test("snapshot previews qualify reply identities without history requests and support legacy sources", async () => {
  const local = host("local"), remote = host("remote")
  local.rows([{...row,replyPreview:[{id:"saved",requestID:"send",kind:"answer",text:"yes",at:2,revision:1,status:"admitted"}]}])
  const inbox = aggregateInbox([local.source, remote.source])
  try {
    const snapshot = await inbox.snapshotSources(() => {})
    expect(snapshot.messages[0].replyPreview?.[0].id).toBe(identity("local","reply","saved"))
    expect(snapshot.messages[1].replyPreview).toBeUndefined()
    expect(snapshot.completeMessageSources).toEqual(["local","remote"])
    expect(local.calls.filter(c => c[0] === "history")).toHaveLength(0)
    expect(remote.calls.filter(c => c[0] === "history")).toHaveLength(0)
  } finally { await inbox.close() }
})

test("count snapshots distinguish complete, partial, unavailable and recovered sources", async () => {
  const local = host("local"), remote = host("remote")
  const inbox = aggregateInbox([local.source, remote.source], 100)
  expect(await inbox.countSnapshot()).toEqual({status: "ok", counts: {blockers: 4, others: 6}, available: 2, total: 2})
  remote.online(false)
  expect(await inbox.countSnapshot()).toEqual({status: "partial", counts: {blockers: 2, others: 3}, available: 1, total: 2})
  local.online(false)
  expect((await inbox.countSnapshot()).status).toBe("unavailable")
  local.online(true); remote.online(true)
  expect((await inbox.countSnapshot()).status).toBe("ok")
  await inbox.close()
})

test("receipt lookup routes and qualifies only requested items on both hosts", async () => {
  const local = host("local"), remote = host("remote")
  local.connection.readState = async items => { local.calls.push(["readState", items]); return items }
  remote.connection.readState = async items => { remote.calls.push(["readState", items]); return items.filter(i => i.revision === 1) }
  const inbox = aggregateInbox([local.source, remote.source])
  const items = [
    {source: "message" as const, id: identity("local", "message", "same"), revision: 2},
    {source: "message" as const, id: identity("remote", "message", "same"), revision: 2},
    {source: "native" as const, id: identity("remote", "native", "same"), revision: 1},
  ]
  try {
    expect(await inbox.api.readState!(items)).toEqual([items[0], items[2]])
    expect(remote.calls).toEqual([["readState", [
      {source: "message", id: "same", revision: 2}, {source: "native", id: "same", revision: 1},
    ]]])
    const calls = local.calls.length
    await expect(inbox.api.readState!([items[0], {...items[1], revision: 0}])).rejects.toThrow("Invalid")
    await expect(inbox.api.readState!([items[0], {...items[1], id: "raw"}])).rejects.toThrow("identity")
    expect(local.calls.length).toBe(calls)
  } finally { await inbox.close() }
})

test("legacy or failed receipt lookup stays unknown without taking message queues offline", async () => {
  const local = host("local"), remote = host("remote")
  local.connection.readState = async items => items
  const inbox = aggregateInbox([local.source, remote.source])
  const items = ["local", "remote"].map(host => ({source: "message" as const, id: identity(host, "message", "same"), revision: 1}))
  try {
    await inbox.api.list()
    await expect(inbox.api.readState!(items)).rejects.toThrow("unsupported")
    expect(inbox.warning()).toContain("remote read status unknown")
    expect(remote.closures).toBe(0)
    expect(await inbox.api.list()).toHaveLength(2)
    remote.connection.readState = async () => { throw {type: "rpc.method_not_found"} }
    await expect(inbox.api.readState!(items)).rejects.toBeDefined()
    expect(remote.closures).toBe(0)
    remote.connection.readState = async () => [{source: "message", id: "private", revision: 1}]
    await expect(inbox.api.readState!(items)).rejects.toThrow("Unexpected")
    remote.connection.readState = async () => []
    expect(await inbox.api.readState!(items)).toEqual([items[0]])
    expect(inbox.warning()).toBeUndefined()
    expect(remote.discoveries).toBe(1)
  } finally { await inbox.close() }
})

test("colliding source IDs stay distinct across messages, history, drafts, reads, replies and checklists", async () => {
  const local = host("local"), remote = host("remote")
  const inbox = aggregateInbox([local.source, remote.source])
  try {
    const rows = await inbox.api.list()
    expect(rows.map(r => r.title)).toEqual(["[local] Identical session", "[remote] Identical session"])
    expect(new Set(rows.flatMap(r => [r.messageID, r.threadID, r.sessionID])).size).toBe(6)
    const a = rows[0], b = rows[1]
    const draft: Draft = {kind: "answer", text: "remote answer", requestID: "same", choice: "yes"}
    await inbox.api.saveDraft(b.messageID, draft)
    expect(await inbox.api.getDraft(a.messageID)).toBeUndefined()
    expect(await inbox.api.getDraft(b.messageID)).toEqual(draft)
    expect((await inbox.api.reply(b.messageID, draft)).id).toBe(identity("remote", "reply", "same"))
    await inbox.api.acknowledge(b.messageID)
    await inbox.api.discardDraft(b.messageID)
    expect(remote.calls.filter(c => ["reply", "acknowledge", "discardDraft"].includes(c[0])).map(c => c[1])).toEqual(["same", "same", "same"])
    expect(local.calls.filter(c => c[0] !== "getDraft")).toEqual([])
    const histories = await Promise.all(rows.map(r => inbox.api.history(r.threadID)))
    expect(histories[0][1].messageID).not.toBe(histories[1][1].messageID)
    expect(histories[0][1].activity).not.toEqual(histories[1][1].activity)
    await inbox.api.markRead([
      {source: "message", id: a.messageID, revision: 1},
      {source: "message", id: b.messageID, revision: 2},
      {source: "native", id: identity("remote", "native", "same"), revision: 1},
    ])
    expect(remote.calls.find(c => c[0] === "markRead")?.[1]).toEqual([
      {source: "message", id: "same", revision: 2}, {source: "native", id: "same", revision: 1},
    ])
    expect(local.calls.find(c => c[0] === "markRead")?.[1]).toEqual([{source: "message", id: "same", revision: 1}])
    const progress = await inbox.api.getChecklist(b.messageID)
    expect(progress.steps[0].id).toBe(b.card?.kind === "checklist" ? b.card.steps[0].id : "")
    await inbox.api.setChecklistStep(b.messageID, progress.steps[0].id, {state: "done"})
    const send = {requestID:"result",text:"Verified",expect:"final",revision:b.revision} as const
    await inbox.api.sendChecklist(b.messageID, send)
    expect(remote.calls).toContainEqual(["sendChecklist","same",send])
    expect(remote.calls.find(c => c[0] === "setChecklistStep")?.slice(1)).toEqual(["same", "same", {state: "done"}])
    await expect(inbox.api.setChecklistStep(a.messageID, progress.steps[0].id, {state: "done"})).rejects.toThrow("another request")
    await expect(inbox.api.reply("same", draft)).rejects.toThrow("identity")
    expect(() => inbox.localSession(b.sessionID)).toThrow("remote")
    expect(inbox.localSession(a.sessionID)).toBe("same")
  } finally { await inbox.close() }
  expect(local.listeners.size + remote.listeners.size).toBe(0)
})

test("either host can be offline; healthy rows/counts survive and recovery rebinds only failed host", async () => {
  const local = host("local"), remote = host("remote")
  const inbox = aggregateInbox([local.source, remote.source])
  try {
    expect(await inbox.api.unreadCounts()).toEqual({blockers: 4, others: 6})
    remote.online(false)
    expect((await inbox.api.list()).map(r => parseIdentity(r.messageID, "message").host)).toEqual(["local"])
    expect(inbox.warning()).toContain("remote unavailable")
    expect(await inbox.api.unreadCounts()).toEqual({blockers: 2, others: 3})
    const discoveries = local.discoveries
    remote.online(true)
    expect(await inbox.api.list()).toHaveLength(2)
    expect(await inbox.api.unreadCounts()).toEqual({blockers: 4, others: 6})
    expect(inbox.warning()).toBeUndefined()
    expect(local.discoveries).toBe(discoveries)
    expect(remote.listeners.size).toBe(1)
    local.online(false)
    expect((await inbox.api.list()).map(r => parseIdentity(r.messageID, "message").host)).toEqual(["remote"])
    expect(inbox.warning()).toContain("local unavailable")
    expect(await inbox.api.unreadCounts()).toEqual({blockers: 2, others: 3})
  } finally { await inbox.close() }
})

test("bounded discovery and cleanup do not discard healthy sources or attach late subscriptions", async () => {
  const local = host("local"), remote = host("remote")
  const pending = Promise.withResolvers<Connection>()
  remote.source.discover = () => pending.promise
  const inbox = aggregateInbox([local.source, remote.source], 25)
  expect(await inbox.api.list()).toHaveLength(1)
  expect(inbox.warning()).toContain("remote")
  await inbox.close()
  pending.resolve(remote.connection)
  await Bun.sleep(10)
  expect(remote.listeners.size).toBe(0)
  expect(remote.closures).toBeGreaterThan(0)
})

test("remote loopback reviews cannot reach local browser, including history/follow-up cards", async () => {
  const local = host("local"), remote = host("remote")
  const review = {...row, card: {kind: "review" as const, brief: "Review", url: "http://127.0.0.1:7777/review"}}
  local.rows([review]); remote.rows([review])
  const inbox = aggregateInbox([local.source, remote.source])
  try {
    const [a, b] = await inbox.api.list()
    expect(a.card?.kind).toBe("review")
    expect(b.card?.kind).toBe("fyi")
    expect(b.card?.brief).toContain("unavailable")
    expect(b).toHaveProperty("queueIndependent", true)
    expect((await inbox.api.history(b.threadID))[0].card?.kind).toBe("fyi")
  } finally { await inbox.close() }
})

test("archive/snooze routing isolates colliding IDs and keeps known hidden state through outages", async () => {
  const local = host("local"), remote = host("remote")
  const inbox = aggregateInbox([local.source, remote.source])
  const message = {source: "message" as const, id: identity("remote", "message", "same"), revision: 1}
  const native = {source: "native" as const, id: identity("remote", "native", "same"), revision: 1}
  try {
    await inbox.api.setTriage([message, native], null)
    expect(local.calls).toEqual([])
    expect(remote.calls).toEqual([["setTriage", [
      {...message, id: "same"}, {...native, id: "same"},
    ], null]])
    expect(await inbox.api.triageState()).toEqual([{...message, until: null}, {...native, until: null}])
    remote.online(false)
    expect(await inbox.api.triageState()).toEqual([{...message, until: null}, {...native, until: null}])
    expect(inbox.warning()).toContain("remote unavailable")
    await expect(inbox.api.setTriage([message], "restore")).rejects.toThrow()
    expect(local.calls).toEqual([])
    remote.online(true)
    await inbox.api.setTriage([message, native], "restore")
    expect(await inbox.api.triageState()).toEqual([])
    await expect(inbox.api.setTriage([message, {...native, id: "same"}], null)).rejects.toThrow("identity")
    expect(remote.calls.filter(c => c[0] === "setTriage")).toHaveLength(2)
  } finally { await inbox.close() }
})

test("successful triage/history cannot erase the warning for missing message rows", async () => {
  const local = host("local"), remote = host("remote")
  remote.connection.list = async () => { throw Error("list unavailable") }
  const inbox = aggregateInbox([local.source, remote.source])
  try {
    expect(await inbox.api.list()).toHaveLength(1)
    await inbox.api.triageState()
    await inbox.api.history(identity("remote", "thread", "same"))
    expect(inbox.warning()).toContain("remote unavailable (messages)")
  } finally { await inbox.close() }
})

test("remote evidence preserves indices and captions without reading same-named local files during annotation", async () => {
  const directory = await mkdtemp(join(tmpdir(), "inbox-evidence-isolation-"))
  const image = join(directory, "same.png"), output = join(directory, "annotation")
  await mkdir(output)
  await writeFile(image, Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), Buffer.alloc(20)]))
  const remote = host("remote")
  remote.rows([{...row, card: {kind: "question", brief: "![Same path](evidence:1)\n\n![Public](evidence:3)",
    evidence: [
      {kind: "image", caption: "Same path", source: image},
      {kind: "video", caption: "Remote loopback", source: "http://localhost:7788/video.mp4"},
      {kind: "image", caption: "Public", source: "https://example.com/image.png"},
      {kind: "mermaid", caption: "Diagram", source: "graph LR; A-->B"},
    ]}}])
  const inbox = aggregateInbox([remote.source])
  try {
    const item = (await inbox.api.list())[0]
    const evidence = item.card!.evidence!
    expect(evidence).toHaveLength(4)
    expect(evidence.map(e => e.caption)).toEqual(["Same path", "Remote loopback", "Public", "Diagram"])
    expect(evidenceUnavailable(evidence[0].source)).toContain("remote")
    expect(evidenceUnavailable(evidence[1].source)).toContain("remote")
    expect(evidence[2].source).toBe("https://example.com/image.png")
    expect(evidence[3].source).toBe("graph LR; A-->B")
    const markdown = await annotationMarkdown(item.body, item.card!, output)
    expect(markdown).toContain("Same path — Evidence unavailable")
    expect(markdown).toContain("Remote loopback — Evidence unavailable")
    expect(markdown).not.toContain(image)
    expect(await readdir(output)).toEqual([])
  } finally { await inbox.close(); await rm(directory, {recursive: true, force: true}) }
})
