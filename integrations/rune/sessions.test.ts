import { expect, test } from "bun:test"
import { aggregateInbox, identity } from "../../src/federation/aggregate"
import type { Connection } from "../../src/tui/client"
import { createBridge } from "./bridge"

const home = "ssh:fixture"
const sid = (host: string, id = "ses_same") => identity(host, "session", id)
const session = (id: string, updated: number, title = "Same title") =>
  ({ id, title, time: { updated }, metadata: { private: true }, location: { directory: "/private" } })
const input = { sessionID: sid(home), text: "  Keep formatting\n", requestID: "send-1" }
type Prompt = { id: string; sessionID: string; text: string; delivery: string }
const admit = ({ id, sessionID, text }: Prompt) => ({ id, sessionID, payload: { text } })
type Fake = {
  list?: (params: { cursor?: string }) => Promise<unknown>
  get?: (params: { sessionID: string }) => Promise<unknown>
  prompt?: (params: Prompt) => Promise<unknown>
}
function fixture(work: Fake, remote: Fake) {
  const sources = [{ id: "local", label: "Work", api: work }, { id: home, label: "Home", api: remote }]
  const inbox = aggregateInbox(sources.map(({ id, label, api }) => ({
    id, label, remote: id === home,
    discover: async () => ({ client: { session: api }, watch: () => () => {} } as unknown as Connection),
  })))
  const bridge = createBridge({ inbox })
  let seq = 0
  return {
    close: bridge.close,
    request: (method: string, params = {}) => bridge.handle({ id: String(++seq), method, params }),
  }
}

test("all root pages, including unlinked sessions, are globally recent-first with exact host identities", async () => {
  const queries: unknown[] = []
  const f = fixture({
    list: async params => {
      queries.push(params)
      return params.cursor
        ? { data: [session("ses_same", 5), session("ses_older", 2, "  ")], cursor: {} }
        : { data: [session("ses_same", 8), { ...session("ses_child", 20), parentID: "ses_same" },
          { ...session("ses_archived", 30), time: { updated: 30, archived: 30 } }], cursor: { next: "older" } }
    },
  }, { list: async () => ({ data: [{ ...session("ses_same", 10), agent: "Project" }], cursor: {} }) })
  try {
    expect(await f.request("sessions.list")).toMatchObject({ ok: true, result: { unavailable: [], sessions: [
      { id: sid(home), agent: "Project", title: "Same title", updatedAt: 10 },
      { id: sid("local"), title: "Same title", updatedAt: 8 },
      { id: sid("local", "ses_older"), title: "ses_older", updatedAt: 2 },
    ] } })
    expect(queries).toEqual([{ limit: 100, parentID: null, archived: false, order: "desc" }, { limit: 100, cursor: "older" }])
  } finally { await f.close() }
})

test("offline and non-advancing hosts are explicit; a healthy empty source recovers independently", async () => {
  let offline = true
  const f = fixture({
    list: async () => ({ data: offline ? [session("ses_same", 1)] : [], cursor: {} }),
  }, {
    list: async () => {
      if (offline) throw Error("private diagnostics")
      return { data: [session("ses_same", 3)], cursor: { next: "loop" } }
    },
  })
  try {
    expect(await f.request("sessions.list")).toEqual({ ok: true, id: "1", result: { unavailable: ["Home"],
      sessions: [{ id: sid("local"), title: "Same title", updatedAt: 1 }] } })
    offline = false
    expect(await f.request("sessions.list")).toEqual({ ok: true, id: "2", result: { sessions: [], unavailable: ["Home"] } })
  } finally { await f.close() }
})

test("continuation queues once per qualified target, including concurrent duplicates, and rejects changed text", async () => {
  const prompts: [string, Prompt][] = []
  const api = (host: string) => ({
    get: async ({sessionID}: {sessionID: string}) => session(sessionID, 1),
    prompt: async (p: Prompt) => { prompts.push([host, p]); return admit(p) },
  })
  const f = fixture(api("local"), api(home))
  try {
    const [a, b] = await Promise.all([f.request("sessions.send", input), f.request("sessions.send", input)])
    expect(prompts).toHaveLength(1)
    const inputID = prompts[0][1].id
    expect(inputID).toMatch(/^msg_[a-f0-9]{26}$/)
    expect(prompts[0]).toEqual([home, { id: inputID, sessionID: "ses_same", text: input.text, delivery: "queue" }])
    for (const response of [a, b]) expect(response).toMatchObject({ ok: true, result: { status: "admitted", inputID } })
    expect(await f.request("sessions.send", { ...input, text: "changed" })).toMatchObject({ ok: false, error: { outcome: "not_started" } })
    expect(await f.request("sessions.send", { ...input, sessionID: sid("local") })).toMatchObject({ ok: true })
    expect(prompts).toHaveLength(2)
    expect(prompts[1][0]).toBe("local")
    expect(prompts[1][1].id).not.toBe(inputID)
  } finally { await f.close() }
})

test("invalid addresses, a missing peer, children, archives and host lookup mismatches cannot fall back or write", async () => {
  let attempts = 0
  const prompt = async (p: Prompt) => { attempts++; return admit(p) }
  const f = fixture({ get: async () => session("ses_same", 1), prompt }, {
    get: async ({ sessionID }) => {
      if (sessionID === "ses_same") throw Error("private diagnostics")
      if (sessionID === "ses_archive") return { id: sessionID, time: { archived: 1 } }
      if (sessionID === "ses_child") return { ...session(sessionID, 3), parentID: "ses_same" }
      return session("ses_wrong", 3)
    }, prompt,
  })
  try {
    for (const sessionID of ["ses_same", sid("other"), identity(home, "message", "ses_same"), sid(home, "../"),
      sid(home), sid(home, "ses_archive"), sid(home, "ses_child"), sid(home, "ses_mismatch")]) {
      const result = await f.request("sessions.send", { ...input, sessionID })
      expect(result).toMatchObject({ ok: false, error: { outcome: "not_started" } })
      expect(JSON.stringify(result)).not.toContain("private")
    }
    expect(await f.request("sessions.send", { ...input, text: "  " })).toMatchObject({ ok: false, error: { code: "invalid_params" } })
    expect(attempts).toBe(0)
  } finally { await f.close() }
})

test("lost and mismatched admissions remain unknown and are never retried", async () => {
  let attempts = 0
  const f = fixture({}, {
    get: async () => session("ses_same", 1),
    prompt: async p => {
      attempts++
      if (attempts === 1) throw Error("private diagnostics")
      return { ...admit(p), sessionID: "ses_other" }
    },
  })
  try {
    for (const requestID of ["a", "a", "b", "b"]) {
      const result = await f.request("sessions.send", { ...input, requestID })
      expect(result).toMatchObject({ ok: false, error: { outcome: "unknown", retryable: false } })
      expect(JSON.stringify(result)).not.toContain("private")
    }
    expect(attempts).toBe(2)
  } finally { await f.close() }
})
