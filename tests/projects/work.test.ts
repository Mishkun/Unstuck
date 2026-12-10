import { expect, test } from "bun:test"
import { mkdir, mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { createBridge } from "../../integrations/rune/bridge"
import { aggregateInbox, identity } from "../../src/federation/aggregate"
import { projectSource, type ProjectReader } from "../../src/projects/source"
import { workStatus } from "../../src/projects/work"
import type { Connection } from "../../src/inbox/client"

test("owner-confirmed work survives bridge restart, stops exclusive agents, and keeps project notes unchanged", async () => {
  const temp = await realpath(await mkdtemp(join(tmpdir(), "project-work-")))
  const root = join(temp, "workspace")
  const path = "projects/example"
  const note = join(root, path, "README.md")
  const contents = `---
areas: ["[[20_Areas/area-testing/SKILL]]"]
fears: [The fixture takes too long.]
---
**Goal.** Validate the work list.
**Done when.** Parking survives a restart.
`
  await mkdir(join(root, path), { recursive: true })
  await mkdir(join(root, "20_Areas/area-testing"), { recursive: true })
  await writeFile(note, contents)
  await writeFile(join(root, "20_Areas/area-testing/SKILL.md"), `---
title: Testing
fears:
  - text: A regression ships.
    reason: Tests used the wrong entry point.
---`)
  const interruption: object[] = [], cancelled: object[] = []
  const sessions = ["ses_member", "ses_shared", "ses_idle"].map(id => ({ id, title: id }))
  const project = { path, name: "Example", status: "in-progress", taskCounts: { open: 0, in_progress: 0, closed: 0 }, tasks: [], sessions }
  const other = { ...project, path: "projects/other", sessions: [sessions[1]] }
  const read: ProjectReader = async (_, args) => {
    expect(["list", "show", "root"]).toContain(args[0])
    return { version: 1, ok: true, data: { root, storage: "files", project, projects: [project, other] } }
  }
  const active = { ses_member: { type: "running" }, ses_shared: { type: "running" }, ses_outsider: { type: "running" } }
  const jobs = [
    { id: "job_member", sessionID: "ses_idle", status: "running" },
    { id: "job_shared", sessionID: "ses_shared", status: "running" },
  ]
  const connection = {
    directory: root,
    client: {
      rpc: () => ({ projectRoot: async () => ({ root }), get: async () => null }),
      session: {
        active: async () => active,
        interrupt: async (args: object) => { interruption.push(args); return { interrupted: true } },
        get: async ({ sessionID }: { sessionID: string }) => ({ id: sessionID, title: sessionID, location: { directory: root } }),
        list: async () => ({ data: [], cursor: {} }),
      },
      form: { list: async () => ({ data: [] }) },
      permission: { request: { list: async () => ({ data: [] }) } },
      experimental: { job: { list: async () => jobs, cancel: async (args: object) => { cancelled.push(args) } } },
    },
  } as unknown as Connection
  const source = () => projectSource(async () => connection, read, undefined, async () => {}, {
    expectedRoot: root, workStateDirectory: join(temp, "local-state"),
  })
  const fixture = () => {
    const inbox = aggregateInbox([{ id: "local", label: "Local", discover: async () => connection }])
    const api = Object.assign(inbox.api, {
      list: async () => [], triageState: async () => [], unreadCounts: async () => ({}), readState: async () => [],
    })
    const bridge = createBridge({ inbox: { ...inbox, api }, projects: source(), forms: async () => ({
      locations: async () => [], pending: async () => [],
    }) as never })
    let index = 0
    return { bridge, ask: (method: string, params = {}) => bridge.handle({ id: String(++index), method, params }) }
  }
  let f = fixture()
  try {
    expect(await f.ask("projects.detail", { path })).toMatchObject({
      ok: true,
      result: { workContext: {
        goal: { text: "Validate the work list.", source: "project" },
        fear: { text: "A regression ships.", reason: "Tests used the wrong entry point.", source: "area · Testing" },
        doneWhen: "Parking survives a restart.",
      } },
    })
    expect(await f.ask("projects.context.change", { path, field: "fear", value: { option: { text: "Forged", source: "project" } } }))
      .toMatchObject({ ok: false, error: { outcome: "not_started" } })
    expect(await f.ask("projects.context.change", { path, field: "goal", value: { custom: "My corrected goal" } })).toMatchObject({ ok: true })
    expect(await f.ask("projects.context.change", { path, field: "fear", value: null })).toMatchObject({ ok: true })
    const action = (action: string, expected: string) => ({ path, action, expected, confirmed: true })
    expect(await f.ask("projects.work.change", { ...action("settle", "active"), confirmed: false })).toMatchObject({ ok: false })
    expect(interruption).toEqual([])
    expect(await f.ask("projects.work.change", action("park", "active")))
      .toMatchObject({ ok: true, result: { state: "parked", warning: "Shared sessions were left running." } })
    expect(interruption).toEqual([{ sessionID: "ses_member", resume: false }])
    expect(cancelled).toEqual([{ id: "job_member" }])
    await f.bridge.close()
    f = fixture()
    expect(await f.ask("projects.list")).toMatchObject({ ok: true, result: [
      expect.objectContaining({ path, workState: "parked" }), expect.objectContaining({ path: "projects/other" }),
    ] })
    expect(await f.ask("snapshot")).toMatchObject({ ok: true, result: {
      parkedWork: [{ path, sessions: [identity("local", "session", "ses_member"), identity("local", "session", "ses_idle")] }],
    } })
    const detail = await f.ask("projects.detail", { path })
    expect(detail).toMatchObject({ ok: true, result: { workContext: { goal: { text: "My corrected goal", source: "owner" } } } })
    if (detail.ok) expect(JSON.parse(JSON.stringify(detail.result)).workContext.fear).toBeUndefined()
    expect(await f.ask("projects.work.change", action("settle", "active"))).toMatchObject({ ok: false, error: { outcome: "not_started" } })
    for (const [command, before, state] of [
      ["resume", "parked", "active"], ["settle", "active", "done"], ["resume", "done", "active"],
      ["drop", "active", "dropped"], ["resume", "dropped", "active"],
    ]) {
      expect(await f.ask("projects.work.change", action(command!, before!))).toMatchObject({ ok: true, result: { state } })
    }
    const until = Date.now() + 86_400_000
    expect(await f.ask("projects.work.change", { ...action("park", "active"), until })).toMatchObject({ ok: true })
    expect(await f.ask("projects.preview")).toMatchObject({ ok: true, result: [
      expect.objectContaining({ path, workState: "parked", parkedUntil: until }), expect.objectContaining({ path: "projects/other" }),
    ] })
    expect(await readFile(note, "utf8")).toBe(contents)
  } finally {
    await f.bridge.close()
    await rm(temp, { recursive: true, force: true })
  }
})

test("a dated park reappears automatically, including after a legacy done project was brought back", () => {
  expect(workStatus({ state: "parked", until: 100, reopened: true }, "done", 99)).toBe("parked")
  expect(workStatus({ state: "parked", until: 100, reopened: true }, "done", 100)).toBe("active")
  expect(workStatus({ state: "parked", until: 100 }, "done", 100)).toBe("done")
  expect(workStatus({ state: "parked" }, "in-progress", 100)).toBe("parked")
})
