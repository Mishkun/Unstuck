import { expect, test } from "bun:test"
import { mkdtemp, realpath, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { Effect, Stream } from "effect"
import plugin from "../../src/plugin/server"
import { projectLookup, toPromise } from "../../src/plugin/adapters"

type Context = Parameters<typeof plugin.effect>[0]
type Editor = Parameters<Parameters<Context["tool"]["transform"]>[0]>[0]
type RegisteredTool = Parameters<Editor["add"]>[0]

async function nativeWorkspace(run: (root: string, socket: string) => Promise<void>) {
  // macOS only allows 104 bytes for a Unix socket path.
  const temporary = process.platform === "darwin" ? "/tmp" : tmpdir()
  const root = await realpath(await mkdtemp(join(temporary, "inb-native-")))
  const socket = join(root, "rpc.sock")
  const previous = {
    AH_PILOT_FILES: process.env.AH_PILOT_FILES,
    AH_PILOT_SERVICE: process.env.AH_PILOT_SERVICE,
  }
  process.env.AH_PILOT_FILES = root
  process.env.AH_PILOT_SERVICE = socket
  try { await run(root, socket) }
  finally {
    for (const [key, value] of Object.entries(previous)) {
      if (value === undefined) delete process.env[key]
      else process.env[key] = value
    }
    await rm(root, { recursive: true, force: true })
  }
}

test("native attribution reads only the native catalog, including archived links", () => nativeWorkspace(async (root, socket) => {
  const requests: unknown[] = []
  const active = { path: "projects/current", name: "Current native title", sessions: [{ id: "ses_One" }] }
  const archived = { path: ".archived/previous", name: "Archived native title", sessions: [{ id: "ses_Two" }] }
  const server = Bun.serve({
    unix: socket,
    async fetch(request) {
      const input = await request.json() as { operation: string; payload: { session?: string } }
      requests.push(input)
      return Response.json({ ok: true, result: input.payload.session ? [active] : [active, archived] })
    },
  })
  const ctx = {
    options: { projectRoot: join(root, "former-workspace") }, location: { directory: join(root, "other-location") },
    session: { get: ({ sessionID }: { sessionID: string }) => Effect.succeed({ title: `Core ${sessionID}` }) },
  } as unknown as Context
  const lookup = projectLookup(ctx)
  try {
    expect(await lookup("ses_One")).toMatchObject({
      title: "Core ses_One", projects: [{ path: active.path, name: active.name }], projectStatus: "ok",
    })
    const batch = await lookup.batch!(["ses_One", "ses_Two", "ses_None"])
    expect(batch.get("ses_Two")).toMatchObject({
      projects: [{ path: archived.path, name: archived.name }], projectStatus: "ok",
    })
    expect(batch.get("ses_None")).toMatchObject({ projects: [], projectStatus: "ok" })
    expect(requests).toEqual([
      { operation: "consumer.projects.list", payload: { files: root, archived: true, membersOnly: true, session: "ses_One" } },
      { operation: "consumer.projects.list", payload: { files: root, archived: true, membersOnly: true } },
    ])
  } finally { await server.stop(true) }
  expect(await lookup("ses_One")).toMatchObject({ projectStatus: "unavailable", projects: [] })
}))

test("registered Inbox settlement tools refuse on native Projects before any legacy read or write", () => nativeWorkspace(async root => {
  const registered = new Map<string, RegisteredTool>()
  const recordIO: string[] = []
  const rpc = Object.assign(() => ({ events: { subscribe: () => Stream.never } }), {
    register: () => Effect.succeed({ events: { emit: () => Effect.void }, dispose: Effect.void }),
  })
  const ctx = {
    rpc, options: { projectRoot: root, idleHandoff: false }, location: { directory: root },
    event: { subscribe: () => Stream.never },
    storage: {
      get: (key: string) => Effect.sync(() => { recordIO.push(key); return undefined }),
      set: (key: string) => Effect.sync(() => { recordIO.push(key) }),
      scan: () => Effect.succeed({ entries: [] }),
    },
    tool: { transform: (transform: (editor: Pick<Editor, "add">) => void) => Effect.sync(() => {
      transform({ add: tool => { registered.set(tool.name, tool) } })
      return { dispose: Effect.void }
    }) },
  } as unknown as Context
  await toPromise(Effect.scoped(Effect.gen(function* () {
    yield* plugin.effect(ctx)
    const ask = registered.get("inbox_project_settlement")!
    const apply = registered.get("inbox_apply_project_settlement")!
    const caller = { sessionID: "ses_One" } as Parameters<RegisteredTool["execute"]>[1]
    expect(ask.description).toContain("project_settle")
    expect(apply.description).toContain("project_apply_decision")
    expect(registered.has("project_settle")).toBe(false)
    expect(registered.has("project_apply_decision")).toBe(false)
    yield* Effect.promise(async () => {
      await expect(toPromise(ask.execute({
        path: "projects/current", requestID: "request", work: "Current", doneWhen: "Finish",
        checked: "It passed", notChecked: "Nothing", recommend: "done", recommendation: "Passed",
      }, caller))).rejects.toMatchObject({ message: expect.stringContaining("native forms") })
      await expect(toPromise(apply.execute({ messageID: `im_${"a".repeat(64)}` }, caller)))
        .rejects.toMatchObject({ message: expect.stringContaining("native forms") })
    })
    expect(recordIO.filter(key => key.startsWith("messages/"))).toEqual([])
  })))
}))
