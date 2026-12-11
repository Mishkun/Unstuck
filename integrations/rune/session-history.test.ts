import { expect, test } from "bun:test"
import { aggregateInbox, identity } from "../../src/federation/aggregate"
import { captureRequestID } from "../../src/idle/notices"
import { connect } from "../../src/inbox/client"
import { publicationID, type MessageRecord, type Publish, type RecordStore } from "../../src/inbox/model"
import { SESSION_HISTORY_PAGE_SIZE, collectSessionHistory, sessionHistoryInbox, SessionHistoryReader } from "../../src/inbox/session-history"
import { createBridge } from "./bridge"

const sessionID = "ses_history"
const at = (created: number) => new Date(created).toISOString()
const message = (id: string, text: string, created = 10) => ({ id, text, type: "user" as const, time: {created} })
function record(publication: Publish, createdAt: number, owner = sessionID): MessageRecord {
  const messageID = publicationID(owner, publication.requestID)
  return {
    ...publication, publication, messageID, sessionID: owner, threadID: publication.threadID ?? messageID,
    createdAt, revision: 1, disposition: "open",
  }
}
function fixtureStore(...records: MessageRecord[]): RecordStore {
  return {
    get: async id => records.find(record => record.messageID === id),
    set: async () => { throw Error("History must be read-only") },
    async *all() { yield* records },
  }
}

test("projects only display text and deduplicates captured turns and stored reply delivery by provenance", async () => {
  const answer = record({
    body: "Decide", requestID: "manual", priority: "async", card: {kind: "question", brief: "Please decide."},
  }, 12)
  answer.privateDrafts = {owner: {kind: "answer", text: "private draft", requestID: "draft"}}
  answer.replies = [{
    id: "msg_reply", kind: "answer", text: "Owner choice", at: 15, revision: 1, requestID: "reply",
    author: "owner", wording: "private wording", status: "admitted",
    delivery: {
      endpoint: "prompt", sessionID, id: "msg_delivery", text: "private delivery envelope",
      description: "Human inbox reply", delivery: "queue",
      metadata: { source: "opencode-async-inbox", replyID: "msg_reply", messageID: answer.messageID, threadID: answer.threadID },
    },
  }]
  const capture = (id: string, body: string, threadID?: string, kind: "ask" | "final" = "final") => record({
    body, priority: "info", threadID, requestID: captureRequestID(id, threadID, kind),
    card: {kind: "fyi", origin: "capture", brief: body},
  }, 14)
  const distinct = record({requestID: "same-text", body: "Repeated\n\nSecond", priority: "info"}, 14)
  const fallback = capture("msg_unavailable", "Only surviving copy")
  const store = fixtureStore(answer,
    capture("msg_assistant", "Repeated"),
    capture("msg_assistant", "Thread update", answer.threadID),
    capture("msg_assistant", "Standalone ask", undefined, "ask"),
    distinct, fallback,
    record({requestID: "other session", body: "private other session", priority: "info"}, 20, "ses_other"))
  const native = async function* () {
    yield message("msg_user", "Owner started")
    yield message("msg_delivery", "private delivery envelope", 16)
    yield {...message("msg_hidden", "private hidden block"), metadata: {hidden: true}}
    yield {...message("msg_synthetic", "private synthetic block"), type: "synthetic" as const}
    yield {
      type: "assistant" as const, id: "msg_assistant", time: {created: 11}, agent: "fixture",
      model: {providerID: "fixture", id: "fixture"},
      content: [
        {type: "text" as const, text: "Repeated"},
        {type: "reasoning" as const, text: "private reasoning"},
        {type: "tool" as const, name: "fixture", id: "tool", time: {created: 11},
          state: {status: "running" as const, input: {secret: "private tool input"}, metadata: {}}},
        {type: "text" as const, text: "Second"},
      ],
    }
  }
  const inbox = await sessionHistoryInbox(store, sessionID, new AbortController().signal)
  const items = await collectSessionHistory(inbox, native())
  expect(items.map(({role, text}) => [role, text])).toEqual([
    ["user", "Owner started"], ["assistant", "Repeated\n\nSecond"], ["inbox", "Decide\n\nPlease decide."],
    ...[distinct, fallback].sort((a,b) => a.messageID < b.messageID ? -1 : 1).map(item => ["inbox", item.body]),
    ["user", "Owner choice"],
  ])
  expect(items[1]).toEqual({id: "msg_assistant", role: "assistant", text: "Repeated\n\nSecond", at: at(11)})
})

test("history reads the owning host, pages older records across a timestamp tie, and rejects foreign cursors", async () => {
  const calls: string[][] = []
  const native = Array.from({length: SESSION_HISTORY_PAGE_SIZE + 1}, (_, index) =>
    message("msg_" + String(index).padStart(3, "0"), "Owner text"))
  const servers = ["local", "remote"].map(host => Bun.serve({hostname: "127.0.0.1", port: 0, async fetch(request) {
    const url = new URL(request.url)
    if (url.pathname === "/api/event") {
      return new Response(new ReadableStream({}), {headers: {"content-type": "text/event-stream"}})
    }
    if (url.pathname.endsWith("/sessionHistoryInbox")) {
      const {input} = await request.json()
      calls.push([host, "inbox", input.sessionID])
      return Response.json({output: [{id: "im_fixture", role: "inbox", text: host, at: at(22)}]})
    }
    if (url.pathname === `/api/session/${sessionID}/message`) {
      const cursor = url.searchParams.get("cursor")
      expect(url.searchParams.get("order")).toBe(cursor ? null : "desc")
      calls.push([host, "native", cursor ?? "first"])
      expect(request.headers.get("x-opencode-capabilities")).toBe("experimental-media-uri")
      return Response.json(cursor === "older"
        ? {data: native.slice(0, 3).reverse(), cursor: {next: null}}
        : {data: native.slice(3).reverse(), cursor: {next: "older"}})
    }
    return new Response(null, {status: 404})
  }}))
  const inbox = aggregateInbox(servers.map((server, index) => {
    const id = index === 0 ? "local" : "remote"
    return {id, label: id, remote: index === 1, discover: () => connect("/fixture", {url: server.url.href})}
  }))
  const bridge = createBridge({inbox, forms: async () => { throw Error("Unrelated form read") }})
  let sequence = 0
  const read = (owner: string, cursor?: string) =>
    bridge.handle({id: String(++sequence), method: "session.history", params: {sessionID: owner, cursor}})
  try {
    const remote = identity("remote", "session", sessionID)
    const local = identity("local", "session", sessionID)
    const result = await read(remote)
    if (!result.ok) throw Error(JSON.stringify(result))
    const first = result.result as Awaited<ReturnType<SessionHistoryReader["page"]>>
    expect(first.items).toHaveLength(SESSION_HISTORY_PAGE_SIZE)
    expect(first.items.at(-1)).toEqual({id: identity("remote", "history", "im_fixture"), role: "inbox", text: "remote", at: at(22)})
    expect(first.cursor).not.toBeNull()
    expect(await read(local, first.cursor!)).toMatchObject({ok: false, error: {code: "history_cursor_unavailable"}})
    expect(await read(identity("remote", "session", "ses_other"), first.cursor!))
      .toMatchObject({ok: false, error: {code: "history_cursor_unavailable"}})
    expect(await read(sessionID)).toMatchObject({ok: false, error: {code: "invalid_target"}})
    expect(await read(remote, "malformed")).toMatchObject({ok: false, error: {outcome: "not_started"}})
    expect(calls).toEqual([["remote", "inbox", sessionID], ["remote", "native", "first"], ["remote", "native", "older"]])
    const older = await read(remote, first.cursor!)
    expect(older).toMatchObject({ok: true, result: {cursor: null, items: [
      {id: identity("remote", "history", "msg_000")}, {id: identity("remote", "history", "msg_001")},
    ]}})
    expect(calls).toHaveLength(3)
    expect(await read(remote, first.cursor!)).toMatchObject({ok: true, result: older.ok && older.result})
    expect(calls).toHaveLength(3)
    const sameSessionIDOnLocal = await read(local)
    expect(sameSessionIDOnLocal).toMatchObject({ok: true, result: {items: expect.arrayContaining([
      {id: identity("local", "history", "im_fixture"), role: "inbox", text: "local", at: at(22)},
    ])}})
    expect(calls.filter(([host]) => host === "local")).toHaveLength(3)
  } finally {
    await bridge.close()
    for (const server of servers) await server.stop(true)
  }
})

test("an expanded view holds across updates and independent concurrent opens capture fresh history", async () => {
  const reader = new SessionHistoryReader()
  const scope = identity("local", "session", sessionID)
  const native = Array.from({length: 101}, (_, index) => message(`msg_${index}`, "History", index))
  const stream = async function* (messages: typeof native) { yield* messages }
  const firstScan = Promise.withResolvers<void>()
  const firstRead = reader.page(scope, undefined, async () => {
    const original = native.slice()
    await firstScan.promise
    return collectSessionHistory([], stream(original))
  })
  const load = () => collectSessionHistory([], stream(native))
  try {
    native.push(message("msg_new", "Backdated arrival", 0))
    native[51] = {...native[51]!, text: "Edited"}
    const reopened = await reader.page(scope, undefined, load)
    expect(reopened.items[0]?.text).toBe("Edited")
    firstScan.resolve()
    const first = await firstRead
    expect(first.items[0]?.text).toBe("History")
    const noRescan = async () => { throw Error("Continuation must not read backend") }
    const [older, replay] = await Promise.all([
      reader.page(scope, first.cursor!, noRescan), reader.page(scope, first.cursor!, noRescan),
    ])
    expect(replay).toEqual(older)
    const last = await reader.page(scope, older.cursor!, noRescan)
    expect(last).toEqual({items: [{id: "msg_0", text: "History", role: "user", at: at(0)}], cursor: null})
    const reopenedOlder = await reader.page(scope, reopened.cursor!, noRescan)
    const reopenedLast = await reader.page(scope, reopenedOlder.cursor!, noRescan)
    expect(reopenedLast.items.map(item => item.id)).toEqual(["msg_0", "msg_new"])
  } finally { firstScan.resolve(); await reader.close() }
})

test("expired, evicted and restarted history cursors fail without reading or substituting a new view", async () => {
  const scope = identity("remote", "session", sessionID)
  const items = Array.from({length: 51}, (_, index) => ({
    ...message(`msg_${index}`, "History"), role: "user" as const, at: at(index),
  }))
  const load = async () => items
  const noRescan = async () => { throw Error("Continuation was rebuilt") }
  const reader = new SessionHistoryReader(60_000, 1)
  const expiring = new SessionHistoryReader(0)
  const restarted = new SessionHistoryReader()
  try {
    const first = await reader.page(scope, undefined, load)
    const latest = await reader.page(scope, undefined, load)
    const expired = await expiring.page(scope, undefined, load)
    for (const [cache, cursor] of [[reader, first.cursor], [restarted, latest.cursor], [expiring, expired.cursor]] as const) {
      await expect(cache.page(scope, cursor!, noRescan)).rejects.toThrow("Collapse and reopen")
    }
    expect(await reader.page(scope, latest.cursor!, noRescan)).toEqual({items: items.slice(0, 1), cursor: null})
    await expect(reader.page(scope, undefined, async () => { throw Error("Origin unavailable") })).rejects.toThrow("Origin unavailable")
    expect(await reader.page(scope, latest.cursor!, noRescan)).toEqual({items: items.slice(0, 1), cursor: null})
  } finally { await Promise.all([reader.close(), expiring.close(), restarted.close()]) }
})
