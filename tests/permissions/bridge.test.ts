import { expect, test } from "bun:test"
import { createBridge, type Response } from "../../integrations/rune/bridge"
import { aggregateInbox, identity } from "../../src/federation/aggregate"
import type { Connection } from "../../src/inbox/client"
import type { NativeForms } from "../../src/forms/native"
import type { NativePermissions } from "../../src/permissions/native"

function fixture() {
  const calls: unknown[][] = []
  const pending = new Set(["local", "remote"])
  let answeredElsewhere = false
  const changes: (() => void)[] = []
  const connection = {
    list: async () => [], history: async () => [], unreadCounts: async () => ({ blockers: 0, others: 0 }),
    triageState: async () => [], readState: async (items: unknown[]) => items.map(item => ({ ...(item as object), read: false })),
    attribution: async () => ({ projects: [{ name: "Inbox", path: "projects/inbox" }], projectStatus: "ok" }),
    watch: () => () => {},
  } as unknown as Connection
  const inbox = aggregateInbox(["local", "remote"].map(id => ({ id, label: id, remote: id === "remote", discover: async () => connection })))
  const forms = async (): Promise<NativeForms> => ({
    active: async () => [], session: async () => ({ directory: "/x" }), list: async () => [],
    changes: async function* () {}, detail: async () => ({ status: "pending" }) as any, reply: async () => {},
  })
  const permissions = async (host: string): Promise<NativePermissions> => ({
    active: async () => ["ses_wt"],
    session: async () => ({ directory: `/${host}/worktree`, title: "Worktree session" }),
    list: async () => pending.has(host) ? [{
      id: "per_1", sessionID: "ses_wt", action: "shell", resources: ["git push origin main"],
      save: ["git push *"], metadata: { description: "Push main" },
    }] : [],
    changes: async function* (signal) {
      while (!signal.aborted) {
        yield await new Promise<void>(resolve => { changes.push(resolve); signal.addEventListener("abort", () => resolve(), { once: true }) })
      }
    },
    reply: async (target, decision, message) => {
      calls.push([host, target, decision, message])
      if (answeredElsewhere) throw { _tag: "PermissionNotFoundError" }
      pending.delete(host)
    },
    pending: async () => pending.has(host),
  })
  const bridge = createBridge({ inbox, forms, permissions })
  let sequence = 0
  const request = (method: string, params = {}) => bridge.handle({ id: String(++sequence), method, params })
  return { bridge, request, calls, changes,
    setPending: (host: string, value: boolean) => { value ? pending.add(host) : pending.delete(host) },
    answerElsewhere: () => { pending.delete("remote"); answeredElsewhere = true },
  }
}
const ok = (response: Response): any => { expect(response.ok).toBe(true); return response.ok ? response.result : undefined }

test("pending approvals from every host appear as blocking native rows with the exact request", async () => {
  const { bridge, request } = fixture()
  try {
    const snapshot = ok(await request("snapshot"))
    expect(snapshot.forms).toHaveLength(2)
    const remote = snapshot.forms.find((row: any) => row.sourceID === "remote")
    expect(remote).toMatchObject({
      id: identity("remote", "native", "permission:per_1"),
      sessionID: identity("remote", "session", "ses_wt"),
      sessionTitle: "[remote] Worktree session", directory: "/remote/worktree",
      body: "Run a shell command: git push origin main",
      permission: {
        action: "shell", verb: "$", hostLabel: "remote", sessionName: "Worktree session", directory: "/remote/worktree",
        resources: ["git push origin main"], save: ["git push *"], metadata: { description: "Push main" },
      },
      projects: [{ name: "Inbox", path: "projects/inbox" }],
    })
    expect(remote.fields.map((field: any) => field.key)).toEqual(["decision", "message"])
    expect(remote.fields[0].options.map((option: any) => option.value)).toEqual(["once", "always", "reject"])
    expect(remote.fields[0].options[1].description).toContain("git push *")
    expect(remote.permission.firstSeen).toBeGreaterThan(0)
    expect(remote.createdAt).toBe(remote.permission.firstSeen)
    expect(snapshot.warning ?? "").not.toContain("approval")
  } finally { await bridge.close() }
})

test("first-seen timestamps survive repeated scans and are used as approval row ages", async () => {
  const { bridge, request, setPending } = fixture()
  try {
    const snapshot = () => request("snapshot.progressive").then(ok)
    const times = (view: any) => Object.fromEntries(view.forms.map((row: any) => [row.sourceID,
      [row.createdAt, row.permission.firstSeen]]))
    setPending("remote", false)
    const local = times(await snapshot()).local
    await Bun.sleep(5)
    setPending("remote", true)
    const first = await snapshot()
    expect(first.completePermissionSources.sort()).toEqual(["local", "remote"])
    expect(times(first).local).toEqual(local)
    expect(times(first).remote[0]).toBeGreaterThan(local[0])
    expect(times(first).remote[0]).toBe(times(first).remote[1])
    setPending("remote", false)
    expect(times(await snapshot())).toEqual({ local })
    setPending("remote", true)
    expect(times(await snapshot())).toEqual(times(first))
  } finally { await bridge.close() }
})

test("an approval reply settles only its own request on its own host; duplicates are harmless", async () => {
  const { bridge, request, calls, answerElsewhere } = fixture()
  try {
    const id = identity("remote", "native", "permission:per_1"), sessionID = identity("remote", "session", "ses_wt")
    expect(ok(await request("form.get", { id, sessionID }))).toEqual({ status: "pending" })
    expect(ok(await request("form.reply", { id, sessionID, answer: { decision: "reject", message: "  not on main  " } })))
      .toEqual({ settlement: "submitted" })
    expect(calls).toEqual([["remote", { id: "per_1", sessionID: "ses_wt" }, "reject", "not on main"]])
    expect(ok(await request("form.get", { id, sessionID }))).toEqual({ status: "answered" })
    answerElsewhere()
    expect(ok(await request("form.reply", { id, sessionID, answer: { decision: "once", message: "ignored" } })))
      .toEqual({ settlement: "already-settled" })
    expect(calls[1]).toEqual(["remote", { id: "per_1", sessionID: "ses_wt" }, "once", undefined])
    const invalid = await request("form.reply", { id, sessionID, answer: { decision: "maybe" } })
    expect(invalid.ok).toBe(false)
    expect(calls).toHaveLength(2)
  } finally { await bridge.close() }
})

test("an approval event on any host invalidates the progressive view", async () => {
  const { bridge, request, changes } = fixture()
  let notified = 0
  const stop = bridge.watchChanged(() => { notified++ })
  try {
    ok(await request("snapshot.progressive", { watchChanges: true }))
    for (let i = 0; i < 50 && changes.length < 2; i++) await Bun.sleep(10)
    expect(changes.length).toBeGreaterThanOrEqual(2)
    for (const resolve of changes.splice(0)) resolve()
    for (let i = 0; i < 50 && notified < 2; i++) await Bun.sleep(10)
    expect(notified).toBeGreaterThanOrEqual(2)
  } finally { stop(); await bridge.close() }
})
