import { expect, test } from "bun:test"
import { PassThrough, Readable } from "node:stream"
import { mkdir, mkdtemp, writeFile, readFile, realpath, stat, rm, symlink } from "node:fs/promises"
import { join } from "node:path"
import { tmpdir } from "node:os"
import { annotateNative, prepareEvidence, createBridge, openNativeSession, runStdio, type Response, type Dependencies } from "./bridge"
import { aggregateInbox, identity } from "../../src/federation/aggregate"
import type { Connection } from "../../src/inbox/client"
import type { NativeForms } from "../../src/forms/native"
import type { Draft, Row } from "../../src/inbox/model"

const row: Row = {
  messageID: "m", threadID: "m", sessionID: "ses_fixture", revision: 1, createdAt: 1,
  title: "Fixture", body: "Choose an option", priority: "blocking", disposition: "open",
  projects: [], projectStatus: "ok", sessionStatus: "known",
  card: { kind: "review", brief: "Fixture review", url: "http://localhost:1234/review" },
}
function fixture(annotate?: Dependencies["annotate"], workspace?: string) {
  const calls: unknown[][] = []
  const drafts = new Map<string, Draft>()
  const watchers = new Map<string, () => void>()
  let failReply = false, failForms = false
  let current = row
  let currentRows: Row[] | undefined
  const connections = new Map(["local", "remote"].map(host => {
    const record = (method: string, ...args: unknown[]) => { calls.push([host, method, ...args]) }
    return [host, {
      list: async () => currentRows ?? [current],
      history: async (id: string) => { record("history", id); return [row] },
      senderStatus: async (id: string) => { record("senderStatus", id); return host === "local" ? "idle" : "working" },
      unreadCounts: async () => ({ blockers: 1, others: 0 }),
      triageState: async () => [],
      markRead: async (...args: unknown[]) => record("markRead", ...args),
      setTriage: async (...args: unknown[]) => record("triage", ...args),
      getDraft: async (id: string) => drafts.get(host + id),
      saveDraft: async (id: string, draft: Draft) => { drafts.set(host + id, draft) },
      discardDraft: async (id: string) => { drafts.delete(host + id) },
      reply: async (...args: unknown[]) => {
        record("reply", ...args)
        if (failReply) throw Error("sensitive provider payload")
        return { id: "reply", status: "admitted" }
      },
      acknowledge: async (...args: unknown[]) => record("acknowledge", ...args),
      getChecklist: async () => ({ steps: [{ id: "step", label: "Verify", state: "open" }] }),
      setChecklistStep: async (...args: unknown[]) => { record("step", ...args); return { steps: [] } },
      sendChecklist: async (...args: unknown[]) => { record("checklist.send", ...args); return { id: "reply", status: "pending" } },
      watch: (fn: () => void) => { watchers.set(host, fn); return () => { watchers.delete(host) } },
    } as unknown as Connection]
  }))
  const inbox = aggregateInbox(["local", "remote"].map(id => ({
    id, label: id, remote: id === "remote", discover: async () => connections.get(id)!,
  })))
  const forms = async (host: string): Promise<NativeForms> => ({
    active: async () => { if (failForms) throw Error("unavailable"); return ["ses_fixture"] },
    session: async () => ({ directory: "/fixture", title: "Fixture" }),
    list: async () => [{ id: "form", sessionID: "ses_fixture", metadata: { kind: "question" } }] as any,
    changes: async function* () {},
    detail: async () => { if (failForms) throw Error("unavailable"); return { status: "pending" } as any },
    reply: async (...args) => { calls.push([host, "form.reply", ...args]); if (failForms) throw Error("unknown") },
  })
  const bridge = createBridge({
    inbox, forms, annotate,
    projects: {
      list: async () => [{ path: "projects/fixture", name: "Fixture", status: "in-progress", open: 1, active: 0, closed: 0 }],
      detail: async () => ({ tasks: [{ id: "t", title: "Fixture", status: "open", deps: [], owners: ["ses_fixture"] }], sessions: [{ id: "ses_fixture", title: "Fixture", status: "idle", sourceID:"local" }], mainSessionID:"ses_fixture" }),
    },
    openSession: async id => { calls.push(["openSession", id]); return { action: "existing" } },
    workspace,
    reveal: async path => { calls.push(["reveal",path]) },
    openURL: async url => { calls.push(["openURL", url]) },
  })
  let sequence = 0
  const request = (method: string, params = {}) => bridge.handle({ id: String(++sequence), method, params })
  return { bridge, inbox, connections, watchers, request, calls, setRow: (value: Row) => { current = value },
    setRows: (values: Row[]) => { currentRows = values },
    setFailReply: () => { failReply = true }, setFailForms: () => { failForms = true } }
}
function result(response: Response): any {
  expect(response.ok).toBe(true)
  return response.ok ? response.result : undefined
}
const messageID = identity("remote", "message", "m")
const draft = { kind: "answer", text: "Fixture answer", requestID: "fixture-request", choice: "Option" }

test("the thread reads the sender's live status only on the owning host", async () => {
  const f = fixture()
  try {
    const status = (host: string) => f.request("session.status", {sessionID:identity(host, "session", "ses_fixture")})
    expect(result(await status("remote"))).toEqual({status:"working"})
    expect(result(await status("local"))).toEqual({status:"idle"})
    f.connections.get("remote")!.senderStatus = async () => { throw Error("Status offline") }
    expect(result(await status("remote"))).toEqual({status:"unknown"})
    expect(f.calls).toEqual([["remote","senderStatus","ses_fixture"],["local","senderStatus","ses_fixture"]])
    expect(f.inbox.warning()).toBeUndefined()
    expect(await f.request("session.status", {sessionID:"ses_fixture"})).toMatchObject({ok:false,error:{outcome:"not_started"}})
  } finally { await f.bridge.close() }
})

test("a presentation file opens from its local message brief, never from another host or a stale link", async () => {
  const f=fixture(), dir=await mkdtemp(join(tmpdir(),"inbox-deck-link-"))
  try {
    const file=join(dir,"Example — краткий обзор.pdf")
    await writeFile(file,"%PDF-test")
    f.setRow({...row,card:{kind:"fyi",brief:`Файл: \`${file}\`. 32 слайда, 16:9.`}})
    const open=(host:string,href:string)=>f.request("file.open",{messageID:identity(host,"message","m"),href})
    expect(await open("remote",file)).toMatchObject({ok:false,error:{outcome:"not_started"}})
    expect(await open("local","/tmp/different.pdf")).toMatchObject({ok:false,error:{outcome:"not_started"}})
    expect(await open("local",file)).toMatchObject({ok:true,result:{opened:true}})
    f.setRow({...row,card:{kind:"fyi",brief:"Deck withdrawn."}})
    expect(await open("local",file)).toMatchObject({ok:false,error:{outcome:"not_started"}})
    expect(f.calls.filter(c=>c[0]==="openURL")).toEqual([["openURL",await realpath(file)]])
  } finally {await f.bridge.close();await rm(dir,{recursive:true,force:true})}
})

test("native image drafts and attachment-only replies preserve bytes across local and federated owners", async () => {
  const image = { name: "fixture.png", mime: "image/png",
    data: "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEklEQVR4nGP4z8DAAMIM/4EAAB/uBfsL2WiLAAAAAElFTkSuQmCC" }
  const f = fixture()
  try {
    for (const host of ["local", "remote"]) {
      const messageID = identity(host, "message", "m")
      const draft = { kind: "followup", text: "", requestID: `image-${host}`, images: [image] }
      result(await f.request("draft.save", { messageID, draft }))
      expect(result(await f.request("draft.get", { messageID }))).toEqual(draft)
      const preview = result(await f.request("images.open", { image }))
      expect(preview.opened).toBe(true)
      const path = f.calls.findLast(c => c[0] === "openURL")![1] as string
      expect((await readFile(path)).toString("base64")).toBe(image.data)
      result(await f.request("reply", { messageID, draft }))
      expect(f.calls.findLast(c => c[0] === host && c[1] === "reply")).toEqual([host, "reply", "m", draft])
      result(await f.request("draft.save", { messageID, draft: { ...draft, images: [] } }))
      expect(result(await f.request("draft.get", { messageID })).images).toEqual([])
    }
    const invalid = await f.request("reply", { messageID, draft: { ...draft, images: [{ ...image, mime: "image/svg+xml" }] } })
    expect(invalid).toMatchObject({ ok: false, error: { outcome: "not_started" } })
    expect(await f.request("form.reply", { id: identity("remote", "native", "form"),
      sessionID: identity("remote", "session", "ses_fixture"), answer: {}, images: [image] }))
      .toMatchObject({ ok: false, error: { outcome: "not_started" } })
  } finally { await f.bridge.close() }
})

test("changed notifications opt in only after validated progressive request; bursts coalesce and EOF unsubscribes", async () => {
  const f = fixture(), input = new PassThrough()
  f.inbox.api.readState = async () => []
  let lists = 0
  for (const connection of f.connections.values()) {
    const list = connection.list
    connection.list = async filters => { lists++; return list(filters) }
  }
  const output: any[] = []
  const waiters = new Map<string, () => void>()
  const running = runStdio(f.bridge, input, line => {
    const response = JSON.parse(line)
    output.push(response)
    if (!response.partial) waiters.get(response.id ?? response.event)?.()
  })
  const request = async (id: string, method: string, params = {}) => {
    const done = Promise.withResolvers<void>()
    waiters.set(id, done.resolve)
    input.write(JSON.stringify({ id, method, params }) + "\n")
    await done.promise
  }
  try {
    await request("legacy", "snapshot")
    f.watchers.get("local")!()
    await Promise.resolve()
    expect(output.some(row => row.event)).toBe(false)
    await request("invalid", "snapshot.progressive", { unsupported: true })
    f.watchers.get("local")!()
    await Promise.resolve()
    expect(output.some(row => row.event)).toBe(false)
    await request("older-progressive-client", "snapshot.progressive")
    f.watchers.get("local")!()
    await Promise.resolve()
    expect(output.some(row => row.event)).toBe(false)
    await request("progressive", "snapshot.progressive", { watchChanges: true })
    const listed = lists
    const changed = Promise.withResolvers<void>()
    waiters.set("changed", changed.resolve)
    f.watchers.get("local")!()
    f.watchers.get("remote")!()
    f.watchers.get("local")!()
    await changed.promise
    expect(output.filter(row => row.event)).toEqual([{ event: "changed" }])
    expect(lists).toBe(listed)
    // Notification itself performs no reads or writes; it leaves the transport usable.
    await request("draft", "draft.save", { messageID, draft })
    expect(output.find(row => row.id === "draft")).toMatchObject({ ok: true })
    const late = f.watchers.get("local")!
    input.end()
    await running
    late()
    await Promise.resolve()
    expect(output.filter(row => row.event)).toHaveLength(1)
    expect(f.watchers.size).toBe(0)
  } finally { input.end(); await running }
})

test("progressive sources publish before remote list and receipts, with coupled coverage and no counts", async () => {
  const f = fixture()
  const remote = Promise.withResolvers<void>(), receipts = Promise.withResolvers<void>()
  const localReady = Promise.withResolvers<void>(), remoteReady = Promise.withResolvers<void>()
  const partials: Response[] = []
  const calls: string[] = []
  for (const [host, connection] of f.connections) {
    connection.list = async filters => {
      expect(filters).toEqual({ disposition: "all", limit: 100 })
      calls.push(`${host}:list`)
      if (host === "remote") await remote.promise
      return [row]
    }
    connection.triageState = async () => { calls.push(`${host}:triage`); return [] }
    connection.unreadCounts = async () => { throw Error("must not scan counts") }
  }
  f.inbox.api.readState = async () => { await receipts.promise; return [] }
  let finished = false
  const pending = f.bridge.handle({ id: "progress", method: "snapshot.progressive" }, response => {
    if (!result(response).messages) return
    partials.push(response)
    if (result(response).sourceID === "local") localReady.resolve()
    else remoteReady.resolve()
  }).then(response => { finished = true; return response })
  try {
    await localReady.promise
    expect(partials).toHaveLength(1)
    expect(partials[0]).toMatchObject({ id: "progress", ok: true, partial: true })
    expect(result(partials[0]).messages[0].messageID).toBe(identity("local", "message", "m"))
    expect(finished).toBe(false)
    remote.resolve()
    await remoteReady.promise
    expect(result(partials[1]).messages[0].card.kind).toBe("fyi")
    expect(finished).toBe(false)
    receipts.resolve()
    const snapshot = result(await pending)
    expect(snapshot.completeMessageSources).toEqual(["local", "remote"])
    expect(snapshot.sourceIDs).toEqual(["local", "remote"])
    expect(snapshot.completeFormSources.sort()).toEqual(["local", "remote"])
    expect(snapshot.read).toEqual([])
    expect(snapshot).not.toHaveProperty("counts")
    expect(calls.sort()).toEqual(["local:list", "local:triage", "remote:list", "remote:triage"])
  } finally { remote.resolve(); receipts.resolve(); await pending; await f.bridge.close() }
})

test("failed triage never publishes messages; form coverage is independent; warning recovers", async () => {
  const f = fixture()
  const partials: Response[] = []
  try {
    f.inbox.api.readState = async () => []
    f.connections.get("remote")!.triageState = async () => { throw Error("sensitive provider payload") }
    const snapshot = result(await f.bridge.handle({ id: "partial", method: "snapshot.progressive" }, r => partials.push(r)))
    expect(partials.filter(r => result(r).messages).map(r => result(r).sourceID)).toEqual(["local"])
    expect(snapshot.completeMessageSources).toEqual(["local"])
    expect(snapshot.messages).toHaveLength(1)
    expect(snapshot.completeFormSources.sort()).toEqual(["local", "remote"])
    expect(JSON.stringify(snapshot)).not.toContain("sensitive")
    expect(snapshot.warning).toContain("archive/snooze unavailable")
    f.connections.get("remote")!.triageState = async () => []
    const recovered = result(await f.request("snapshot.progressive"))
    expect(recovered.warning).toBeUndefined()
    expect(recovered.completeMessageSources).toEqual(["local", "remote"])
    f.setFailForms()
    const incomplete = result(await f.request("snapshot.progressive"))
    expect(incomplete.completeFormSources).toEqual([])
    expect(incomplete.completeMessageSources).toEqual(["local", "remote"])
  } finally { await f.bridge.close() }
})

test("native forms appear before scoped attribution and survive attribution failure", async () => {
  const f = fixture()
  const remoteOwner = Promise.withResolvers<void>(), preliminary = Promise.withResolvers<void>()
  const messageReady = Promise.withResolvers<void>()
  const calls: string[] = []
  for (const [source, c] of f.connections) {
    c.attribution = async sid => {
      calls.push(`${source}:${sid}`)
      if (source === "local") throw Error("local project lookup offline")
      await remoteOwner.promise
      return { title:"Fixture", sessionStatus:"known", projectStatus:"ok",
        projects:[{path:"projects/shared",name:"Remote display title"}] }
    }
  }
  let finished = false
  const pending = f.bridge.handle({id:"form-progress",method:"snapshot.progressive"}, response => {
    const part = result(response)
    if (part.sourceID === "local" && part.messages) messageReady.resolve()
    if (part.sourceID === "remote" && part.forms) {
      expect(part.forms[0]).toMatchObject({
        id:identity("remote", "native", "form"), sessionID:identity("remote", "session", "ses_fixture"),
      })
      expect(part.forms[0]).not.toHaveProperty("projects")
      preliminary.resolve()
    }
  }).then(response => {finished = true; return response})
  try {
    await Promise.all([preliminary.promise, messageReady.promise])
    expect(finished).toBe(false)
    remoteOwner.resolve()
    const snapshot = result(await pending)
    expect(snapshot.messages).toHaveLength(2)
    expect(snapshot.forms).toEqual([
      expect.objectContaining({sourceID:"local", projectStatus:"unavailable", projects:[]}),
      expect.objectContaining({sourceID:"remote", projectStatus:"ok",
        projects:[{path:"projects/shared",name:"Remote display title"}]}),
    ])
    expect(calls.sort()).toEqual(["local:ses_fixture", "remote:ses_fixture"])
    const repeated: Response[] = []
    await f.bridge.handle({id:"form-repeat",method:"snapshot.progressive"}, r => repeated.push(r))
    expect(repeated).toHaveLength(2)
    expect(repeated.every(r => Array.isArray(result(r).messages))).toBe(true)
  } finally {remoteOwner.resolve(); await pending; await f.bridge.close()}
})

test("stdio progressive refresh bypasses FIFO actions and drains on EOF", async () => {
  const f = fixture()
  const remote = Promise.withResolvers<void>(), saving = Promise.withResolvers<void>()
  const localReady = Promise.withResolvers<void>(), saved = Promise.withResolvers<void>()
  const triaged = Promise.withResolvers<void>()
  f.connections.get("remote")!.list = async () => { await remote.promise; return [row] }
  f.connections.get("local")!.saveDraft = async () => {
    saved.resolve()
    await saving.promise
    f.calls.push(["save"])
    return {}
  }
  f.connections.get("local")!.setTriage = async () => { f.calls.push(["triage"]); triaged.resolve() }
  f.inbox.api.readState = async () => []
  const output: any[] = []
  let closed = false
  const close = f.bridge.close
  f.bridge.close = async () => { closed = true; await close() }
  const localID = identity("local", "message", "m")
  const input = new PassThrough()
  input.write([
    { id: "refresh", method: "snapshot.progressive", params: { watchChanges: true } },
    { id: "save", method: "draft.save", params: { messageID: localID, draft } },
    { id: "triage", method: "triage", params: { items: [{ source: "message", id: localID, revision: 1 }], until: null } },
  ].map(request => JSON.stringify(request) + "\n").join(""))
  const running = runStdio(f.bridge, input, line => {
    const response = JSON.parse(line); output.push(response)
    if (response.partial && response.result.sourceID === "local" && response.result.messages) localReady.resolve()
  })
  try {
    await Promise.all([localReady.promise, saved.promise])
    expect(closed).toBe(false)
    expect(f.calls).toEqual([])
    f.watchers.get("local")!()
    await Promise.resolve()
    expect(output.filter(r => r.event)).toEqual([{ event: "changed" }])
    expect(output.some(r => r.id === "refresh" && !r.partial)).toBe(false)
    saving.resolve()
    await triaged.promise
    expect(f.calls).toEqual([["save"], ["triage"]])
    expect(closed).toBe(false)
    input.end()
    remote.resolve()
    await running
    expect(output.filter(r => !r.partial && r.id).map(r => r.id)).toEqual(["save", "triage", "refresh"])
    expect(closed).toBe(true)
  } finally { input.end(); saving.resolve(); remote.resolve(); await running }
})

test("progressive request IDs and params are validated before any partial", async () => {
  const f = fixture(), partials: Response[] = []
  try {
    for (const request of [
      { id: "", method: "snapshot.progressive" },
      { id: "x", method: "snapshot.progressive", params: { secret: true } },
      { id: "x", method: "snapshot.progressive" },
    ]) expect((await f.bridge.handle(request, r => partials.push(r))).ok).toBe(false)
    expect(partials).toEqual([])
  } finally { await f.bridge.close() }
})

test("progressive retains configuration warnings but never stale legacy warning lanes", async () => {
  const f = fixture()
  try {
    f.inbox.api.readState = async () => []
    Object.assign(f.inbox, { configurationWarning: "Remote source configuration unavailable" })
    f.inbox.warning = () => "stale legacy counts failure"
    const snapshot = result(await f.request("snapshot.progressive"))
    expect(snapshot.warning).toBe("Remote source configuration unavailable")
    expect(snapshot.sourceIDs).toEqual(["local", "remote"])
  } finally { await f.bridge.close() }
})

test("snapshot is read-only, preserves federation and retained forms with warnings", async () => {
  const f = fixture()
  try {
    const snap = result(await f.request("snapshot"))
    expect(snap.messages).toHaveLength(2)
    expect(snap.forms).toHaveLength(2)
    expect(snap.forms[1].id).toBe(identity("remote", "native", "form"))
    expect(snap.messages[1].card.kind).toBe("fyi") // remote localhost stays non-actionable
    expect(f.calls).toEqual([])
    f.setFailForms()
    const next = result(await f.request("snapshot"))
    expect(next.forms).toHaveLength(2)
    expect(next.warning).toContain("native forms incomplete")
  } finally { await f.bridge.close() }
})

test("snapshot returns exact confirmed read receipts, batching messages and native forms at 500", async () => {
  const f = fixture()
  try {
    f.setRows(Array.from({ length: 251 }, (_, i) => ({ ...row, messageID: `fixture-${i}`, revision: 3 })))
    const batches: any[][] = []
    f.inbox.api.readState = async items => {
      batches.push(items)
      return items.filter(item => item.source === "native" || item.id === identity("local", "message", "fixture-0"))
    }
    const snapshot = result(await f.request("snapshot"))
    expect(batches.map(items => items.length)).toEqual([500, 4])
    expect(snapshot.messages).toHaveLength(502)
    expect(snapshot.forms).toHaveLength(2)
    expect(snapshot.read).toEqual([
      { source: "message", id: identity("local", "message", "fixture-0"), revision: 3 },
      { source: "native", id: identity("local", "native", "form"), revision: 1 },
      { source: "native", id: identity("remote", "native", "form"), revision: 1 },
    ])
    expect(snapshot.warning).toBeUndefined()
    expect(f.calls).toEqual([])
  } finally { await f.bridge.close() }
})

test("receipt capability/failure is nonfatal and omits read even after earlier batch succeeded", async () => {
  const f = fixture()
  try {
    f.inbox.api.readState = undefined
    const unsupported = result(await f.request("snapshot"))
    expect(Object.hasOwn(unsupported, "read")).toBe(false)
    expect(unsupported.messages).toHaveLength(2)
    expect(unsupported.warning).toContain("Read status unknown")
    f.setRows(Array.from({ length: 251 }, (_, i) => ({ ...row, messageID: `fixture-${i}` })))
    let batch = 0
    f.inbox.api.readState = async items => {
      if (++batch === 2) throw Error("unavailable")
      return items
    }
    const partial = result(await f.request("snapshot"))
    expect(batch).toBe(2)
    expect(Object.hasOwn(partial, "read")).toBe(false)
    expect(partial.messages).toHaveLength(502)
    expect(partial.counts).toEqual({ blockers: 2, others: 0 })
    expect(partial.warning).toContain("Read status unknown")
    f.inbox.api.readState = async () => []
    const recovered = result(await f.request("snapshot"))
    expect(recovered.read).toEqual([])
    expect(recovered.warning).toBeUndefined()
    expect(f.calls).toEqual([])
  } finally { await f.bridge.close() }
})

test("private drafts, reply/ack/checklist/history and epoch triage route exactly once", async () => {
  const f = fixture()
  try {
    await f.request("draft.save", { messageID, draft })
    expect(result(await f.request("draft.get", { messageID }))).toEqual(draft)
    expect(result(await f.request("draft.get", { messageID: identity("local", "message", "m") }))).toBeNull()
    expect(result(await f.request("reply", { messageID, draft })).id).toBe(identity("remote", "reply", "reply"))
    await f.request("acknowledge", { messageID })
    const stepID = result(await f.request("checklist.get", { messageID })).steps[0].id
    await f.request("checklist.set", { messageID, stepID, patch: { state: "done", note: "Verified" } })
    const final = { requestID: "final", expect: "final", revision: 1, text: "verified" };
    result(await f.request("checklist.send", { messageID, ...final }))
    await f.request("history", { threadID: identity("remote", "thread", "m") })
    const items = [{ source: "message", id: messageID, revision: 1 }]
    for (const until of [null, 1900000000000, "restore"]) result(await f.request("triage", { items, until }))
    await f.request("markRead", { items })
    await f.request("draft.discard", { messageID })
    expect(result(await f.request("draft.get", { messageID }))).toBeNull()
    expect(f.calls.every(call => call[0] === "remote")).toBe(true)
    expect(f.calls.filter(call => call[1] === "reply")).toHaveLength(1)
    expect(f.calls).toContainEqual(["remote", "step", "m", "step", { state: "done", note: "Verified" }])
    expect(f.calls).toContainEqual(["remote", "checklist.send", "m", final])
    expect(f.calls).toContainEqual(["remote", "triage", [{ source: "message", id: "m", revision: 1 }], 1900000000000])
  } finally { await f.bridge.close() }
})

test("ambiguous action is not replayed; invalid batches and cross-source targets never write", async () => {
  const f = fixture()
  try {
    f.setFailReply()
    const request = { id: "write", method: "reply", params: { messageID, draft } }
    expect(await f.bridge.handle(request)).toMatchObject({ ok: false, error: { outcome: "unknown", retryable: false } })
    expect(JSON.stringify(await f.bridge.handle({ ...request, id: "write2" }))).not.toContain("sensitive")
    expect(await f.bridge.handle(request)).toMatchObject({ ok: false, error: { code: "duplicate_id", outcome: "not_started" } })
    const count = f.calls.length
    expect(await f.request("markRead", { items: [
      { source: "message", id: messageID, revision: 1 }, { source: "message", id: "raw", revision: 1 },
    ] })).toMatchObject({ ok: false, error: { code: "invalid_target" } })
    expect(await f.request("checklist.set", {
      messageID, stepID: identity("local", "step", JSON.stringify(["m", "step"])), patch: { state: "done" },
    })).toMatchObject({ ok: false })
    expect(f.calls).toHaveLength(count)
  } finally { await f.bridge.close() }
})

test("native answers route to source, recover unknown outcomes without reply replay", async () => {
  const f = fixture()
  try {
    const target = { id: identity("remote", "native", "form"), sessionID: identity("remote", "session", "ses_fixture") }
    expect(result(await f.request("form.get", target))).toEqual({ status: "pending" })
    expect(result(await f.request("form.reply", { ...target, answer: { field: ["one"] } }))).toEqual({ settlement: "submitted" })
    f.setFailForms()
    expect(result(await f.request("form.reply", { ...target, answer: { field: "two" } }))).toEqual({ settlement: "unknown" })
    expect(f.calls.filter(call => call[1] === "form.reply")).toHaveLength(2)
    expect(await f.request("form.reply", { ...target, sessionID: identity("local", "session", "ses_fixture"), answer: {} }))
      .toMatchObject({ ok: false, error: { outcome: "not_started" } })
  } finally { await f.bridge.close() }
})

test("projects produce local qualified session targets; review cannot open remote loopback", async () => {
  const f = fixture()
  try {
    const projects = result(await f.request("projects.list"))
    expect(projects[0].path).toBe("projects/fixture")
    const detail = result(await f.request("projects.detail", { path: projects[0].path }))
    expect(detail.tasks[0].owners).toEqual([detail.sessions[0].id])
    expect(detail.mainSessionID).toBe(detail.sessions[0].id)
    result(await f.request("session.open", { sessionID: detail.sessions[0].id }))
    expect(await f.request("session.open", { sessionID: identity("remote", "session", "ses_fixture") }))
      .toMatchObject({ ok: false, error: { outcome: "not_started", message: expect.stringContaining("Rex on the source host") } })
    result(await f.request("review.open", { messageID: identity("local", "message", "m") }))
    expect(await f.request("review.open", { messageID })).toMatchObject({ ok: false })
    expect(f.calls).toEqual([["openSession", "ses_fixture"], ["openURL", "http://localhost:1234/review"]])
  } finally { await f.bridge.close() }
})

test("Finder session opener preflights local app and opens only the exact SID in a separate workspace", async () => {
  const calls: string[][] = []
  let apps = 1
  const io = {
    which: (name: string) => `/fixture/${name}`,
    directory: async () => true,
    command: async (_path: string, args: string[]) => {
      calls.push(args)
      if (args.includes("ls")) return JSON.stringify({ clients: Array.from({ length: apps }, () => ({
        client_id: "client:fixture", info: { kind: "app", platform: "macos" },
        principal: { transport: "unix", pid: 1234 }, connection_state: "connected",
      })) })
      if (args.includes("actions")) return JSON.stringify({ actions: [{ name: "session.select" }] })
      if (args.includes("new")) return JSON.stringify({ session_id: "session:new", initial_windows: [{ window_id: "window:new" }] })
      if (args.includes("inspect")) return JSON.stringify({ session_id: "session:new", active_window_id: "window:new" })
      return ""
    },
  }
  const read = async (id: string) => ({ id, location: { directory: "/fixture" } })
  expect(await openNativeSession("ses_fixture", read, io)).toEqual({ action: "new_workspace", session: "session:new", window: "window:new" })
  const created = calls.find(args => args.includes("new"))!
  expect(created.slice(created.indexOf("--") + 1)).toEqual(["/fixture/opencode", "--session", "ses_fixture", "/fixture"])
  expect(calls.filter(args => args.includes("new"))).toHaveLength(1)
  expect(calls.at(-1)).toContain("1234")
  calls.length = 0
  apps = 2
  await expect(openNativeSession("ses_fixture", read, io)).rejects.toThrow("exactly one")
  expect(calls.some(args => args.includes("new") || args.includes("do"))).toBe(false)
})

test("NDJSON handles malformed lines, null results, duplicate IDs and ordered writes", async () => {
  const f = fixture(), lines: string[] = []
  const input = Readable.from([
    "not-json\n",
    JSON.stringify({ id: "1", method: "draft.save", params: { messageID, draft } }) + "\n",
    JSON.stringify({ id: "2", method: "draft.get", params: { messageID } }) + "\n",
    JSON.stringify({ id: "2", method: "draft.get", params: { messageID } }) + "\n",
  ])
  await runStdio(f.bridge, input, line => { lines.push(line) })
  expect(lines.map(line => JSON.parse(line))).toMatchObject([
    { id: null, ok: false, error: { code: "invalid_json" } },
    { id: "1", ok: true, result: null },
    { id: "2", ok: true, result: draft },
    { id: "2", ok: false, error: { code: "duplicate_id" } },
  ])
})

test("stale media/checklist actions stop, while replies preserve service semantics", async () => {
  const f = fixture()
  try {
    f.setRow({ ...row, revision: 2, card: { kind: "question", brief: "Fixture", evidence: [
      { kind: "image", caption: "Fixture", source: "https://example.com/image.png" },
    ] } })
    expect(await f.request("evidence.open", { messageID, index: 0, expectedRevision: 1 }))
      .toMatchObject({ ok: false, error: { outcome: "not_started" } })
    expect(await f.request("checklist.set", { messageID, expectedRevision: 1,
      stepID: identity("remote", "step", JSON.stringify(["m", "step"])), patch: { state: "done" } }))
      .toMatchObject({ ok: false, error: { code: "revision_mismatch" } })
    expect(f.calls).toEqual([])
    result(await f.request("reply", { messageID, draft, expectedRevision: 1 }))
    result(await f.request("evidence.open", { messageID, index: 0, expectedRevision: 2 }))
    expect(f.calls).toContainEqual(["openURL", "https://example.com/image.png"])
    expect(await f.request("evidence.open", { messageID, index: 99 })).toMatchObject({ ok: false })
    expect(await f.request("evidence.open", { messageID, index: 0, source: "/arbitrary" })).toMatchObject({ ok: false })
  } finally { await f.bridge.close() }
})

test("workspace media opens a checked copy and Finder selects only the local original", async () => {
  const temp = await realpath(await mkdtemp(join(tmpdir(), "inbox-evidence-")))
  const root = join(temp, ".workspace")
  const dir = join(root, "projects", "demo", "visual")
  const f = fixture(undefined, root)
  try {
    await mkdir(dir, {recursive:true})
    const file = join(dir, "sheet.png")
    const bytes = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=", "base64")
    await writeFile(file, bytes)
    const set = (source:string) => f.setRow({...row, card:{kind:"decision", brief:"Test", recommendation:"Review",
      choices:[{label:"A",consequence:"A"},{label:"B",consequence:"B"}],
      evidence:[{kind:"image", caption:"Sheet", source}]}})
    set(file)
    const params = {messageID:identity("local","message","m"), index:0, expectedRevision:1}
    result(await f.request("evidence.open", params))
    const preview = f.calls[0][1] as string
    expect(preview).not.toBe(file)
    expect(await readFile(preview)).toEqual(bytes)
    result(await f.request("evidence.open", {...params, reveal:true}))
    expect(f.calls[1]).toEqual(["reveal",file])
    for (const bad of [{messageID}, {index:1}, {expectedRevision:2}]) {
      expect((await f.request("evidence.open", {...params, reveal:true, ...bad})).ok).toBe(false)
    }
    await symlink(dir, join(root,"alias"))
    for (const path of [join(root,"alias","sheet.png"), dir+"/../visual/sheet.png", "https://example.com/image.png"]) {
      set(path)
      expect((await f.request("evidence.open", {...params,reveal:true})).ok).toBe(false)
    }
    await writeFile(file, "not a real png image")
    set(file)
    expect((await f.request("evidence.open", {...params,reveal:true})).ok).toBe(false)
    expect(f.calls).toHaveLength(2)
  } finally { await f.bridge.close(); await rm(temp, {recursive:true,force:true}) }
})

test("media copies validated local images, rejects symlinks/nonmedia/remote-local and cleans bridge previews", async () => {
  const directory = await mkdtemp(join(tmpdir(), "rune-media-test-"))
  const f = fixture()
  try {
    const file = join(directory, "fixture.png")
    await writeFile(file, Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), Buffer.alloc(16)]))
    const evidence = { kind: "image" as const, caption: "Fixture", source: file }
    f.setRow({ ...row, card: { kind: "question", brief: "Fixture", evidence: [evidence] } })
    expect(await f.request("evidence.open", { messageID, index: 0 })).toMatchObject({ ok: false })
    expect(f.calls).toEqual([]) // federated remote path is a sentinel, never opened
    result(await f.request("evidence.open", { messageID: identity("local", "message", "m"), index: 0 }))
    const copied = f.calls[0][1] as string
    expect(copied).not.toBe(file)
    expect(await readFile(copied)).toEqual(await readFile(file))
    expect((await stat(copied)).mode & 0o777).toBe(0o600)
    await f.bridge.close()
    await expect(stat(copied)).rejects.toThrow()
    const link = join(directory, "link.png")
    await symlink(file, link)
    await expect(prepareEvidence({ ...evidence, source: link }, directory)).rejects.toThrow()
    const bad = join(directory, "bad.png")
    await writeFile(bad, "not an image, cannot launch")
    await expect(prepareEvidence({ ...evidence, source: bad }, directory)).rejects.toThrow("format")
    await expect(prepareEvidence({ ...evidence, source: "http://127.0.0.1/image.png" }, directory)).rejects.toThrow("portable")
  } finally { await f.bridge.close(); await rm(directory, { recursive: true, force: true }) }
})

test("annotation job returns feedback separately and never overwrites newer draft", async () => {
  let finish!: (value: string) => void
  const f = fixture(async (_row, signal, opened) => {
    opened()
    return new Promise(resolve => {
      finish = resolve
      signal.addEventListener("abort", () => resolve(undefined), { once: true })
    })
  })
  try {
    f.setRow({ ...row, card: { kind: "question", brief: "Fixture brief" } })
    const started = result(await f.request("annotate.start", { messageID }))
    expect(result(await f.request("annotate.status", started))).toEqual({ status: "open" })
    const changed = { ...draft, text: "New draft text" }
    await f.request("draft.save", { messageID, draft: changed })
    finish("Fixture feedback")
    await new Promise(resolve => setImmediate(resolve))
    expect(result(await f.request("annotate.status", started))).toEqual({ status: "completed", feedback: "Fixture feedback" })
    expect(result(await f.request("draft.get", { messageID }))).toEqual(changed)
    const second = result(await f.request("annotate.start", { messageID }))
    expect(result(await f.request("annotate.cancel", second))).toEqual({ status: "cancelled" })
    expect(f.calls).toEqual([])
  } finally { await f.bridge.close() }
})

test("private annotation subprocess uses isolated HOME and disposes files on feedback", async () => {
  const directory = await mkdtemp(join(tmpdir(), "rune-annotate-test-"))
  try {
    const cli = join(directory, "fixture-cli"), marker = join(directory, "marker.json")
    await writeFile(cli, `#!${process.execPath}
await Bun.write(${JSON.stringify(marker)}, JSON.stringify({home:process.env.HOME,cwd:process.cwd(),browser:process.env.PLANNOTATOR_BROWSER,session:process.env.OPENCODE_SESSION_ID}));
console.error("Plannotator session ready: http://localhost:12345");
await Bun.sleep(100);
console.log(JSON.stringify({decision:"annotated",feedback:"Fixture feedback"}));
`, { mode: 0o700 })
    const urls: string[] = []
    let opened = false
    const result = await annotateNative({ ...row, card: { kind: "question", brief: "Fixture brief" } },
      new AbortController().signal, () => { opened = true },
      { cli, openURL: async url => { urls.push(url) } })
    expect(result).toBe("Fixture feedback")
    expect(opened).toBe(true)
    expect(urls).toEqual(["http://localhost:12345"])
    const meta = JSON.parse(await readFile(marker, "utf8"))
    expect(meta.home.replace(/^\/private/, "")).toBe(meta.cwd.replace(/^\/private/, ""))
    expect(meta.browser).toBe("none")
    expect(meta.session).toBeUndefined()
    await expect(stat(meta.home)).rejects.toThrow()
  } finally { await rm(directory, { recursive: true, force: true }) }
})

test("annotation cancellation kills a stubborn private child and removes its temporary HOME", async () => {
  const directory = await mkdtemp(join(tmpdir(), "rune-annotate-cancel-"))
  try {
    const cli = join(directory, "fixture-cli"), marker = join(directory, "marker.json")
    await writeFile(cli, `#!${process.execPath}
await Bun.write(${JSON.stringify(marker)}, JSON.stringify({home:process.env.HOME}));
process.on("SIGTERM",()=>{});
console.error("Plannotator session ready: http://localhost:12345");
setInterval(()=>{},1000);
`, { mode: 0o700 })
    const controller = new AbortController()
    const result = await annotateNative({ ...row, card: { kind: "question", brief: "Fixture" } },
      controller.signal, () => {}, { cli, openURL: async () => { controller.abort() } })
    expect(result).toBeUndefined()
    const meta = JSON.parse(await readFile(marker, "utf8"))
    await expect(stat(meta.home)).rejects.toThrow()
  } finally { await rm(directory, { recursive: true, force: true }) }
})
