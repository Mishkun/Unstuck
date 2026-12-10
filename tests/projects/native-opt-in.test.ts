import { expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises"
import { join } from "node:path"
import { createBridge, type Response as BridgeResponse } from "../../integrations/rune/bridge"
import { aggregateInbox, identity } from "../../src/federation/aggregate"
import { nativeProjectReader } from "../../src/projects/native"
import type { Connection } from "../../src/inbox/client"

test("native Projects bridge uses canonical work and admits only the pinned local or Home captain", async () => {
  // Unix socket paths on macOS must fit in 104 bytes.
  const scratch = await realpath(await mkdtemp("/tmp/inbox-native-"))
  const files = join(scratch, "files")
  const socket = join(scratch, "native.sock")
  const registration = join(scratch, ".local/state/opencode/service.json")
  const overlay = join(scratch, "legacy-overlay")
  const trapMarker = join(scratch, "pj-invoked")
  const trap = join(scratch, "pj")
  const path = "projects/example", localPath = "projects/local", archive = ".archived/old"
  const localID = "ses_LocalCaptain", homeID = "ses_HomeCaptain", memberID = "ses_Member"
  const remoteOnlyID = "ses_RemoteOnly", unverifiedID = "ses_Unverified", unsharedID = "ses_Unshared"
  const home = "ssh:home"
  const nativeScope = [homeID, remoteOnlyID, unverifiedID, unsharedID]
  const records = [
    { path, name: "Native example", mainSessionID: homeID, sessions: [{ id: homeID, title: "Saved Home" }, { id: memberID, title: "Member" },
      ...[remoteOnlyID, unverifiedID, unsharedID].map(id => ({ id, title: id }))] },
    { path: localPath, name: "Local work", mainSessionID: localID, sessions: [{ id: localID, title: "Local captain" }] },
    { path: archive, name: "Archived work", mainSessionID: memberID, sessions: [{ id: memberID, title: "Member" }] },
  ].map(record => ({ ...record, status: "in-progress", tasks: [], taskCounts: { open: 0, in_progress: 0, closed: 0 } }))
  const env = {
    AH_PILOT_FILES: files, AH_PILOT_SERVICE: socket, XDG_STATE_HOME: join(scratch, ".local/state"),
    INBOX_PROJECT_ROOT: files, INBOX_PROJECT_WORK_STATE_DIR: overlay, OPENCODE_PJ_BIN: trap,
  }
  const previous = Object.fromEntries([...Object.keys(env), "ASYNC_INBOX_SERVICE_FILE"].map(key => [key, process.env[key]]))
  const operations: string[] = []
  const prompts: { host: string; id: string; sessionID: string; delivery: string }[] = []
  const interrupted: string[] = []
  const lookups: string[] = []
  const password = "fixture-only"
  const auth = { type: "basic" as const, username: "opencode", password }
  let coreAuth = auth
  const authorization = "Basic " + Buffer.from(`opencode:${password}`).toString("base64")
  let writer = process.pid, state: "active" | "parked" = "active"
  let goal = { text: "Imported goal", source: "project" }, fear: typeof goal | undefined
  let homeOnLocal = false, homeOff = false, homeMembership = true
  const homeGate = Promise.withResolvers<void>()
  let waitForHome = true
  const core = Bun.serve({
    hostname: "127.0.0.1", port: 0,
    fetch: req => {
      if (new URL(req.url).pathname !== "/api/info") return new Response(null, { status: 404 })
      if (req.headers.get("authorization") !== authorization) return new Response(null, { status: 401 })
      return Response.json({ pid: process.pid, version: "2.4.3" })
    },
  })
  let native: ReturnType<typeof Bun.serve> | undefined
  let bridge: ReturnType<typeof createBridge> | undefined
  try {
    await mkdir(join(files, path), { recursive: true })
    await writeFile(join(files, path, "README.md"), "# Superseded prose title\n")
    await writeFile(trap, `#!/bin/sh\ntouch '${trapMarker}'\nexit 91\n`, { mode: 0o700 })
    await mkdir(join(scratch, ".local/state/opencode"), { recursive: true })
    await writeFile(registration, JSON.stringify({ url: core.url.origin, pid: process.pid, version: "2.4.3", password }), { mode: 0o600 })
    Object.assign(process.env, env)
    delete process.env.ASYNC_INBOX_SERVICE_FILE
    native = Bun.serve({
      unix: socket,
      async fetch(req) {
        const { operation, payload } = await req.json() as { operation: string; payload: Record<string, any> }
        operations.push(operation)
        if (req.method !== "POST" || new URL(req.url).pathname !== "/command" || payload.files !== files)
          return Response.json({ ok: false, error: "Unexpected native consumer address" }, { status: 400 })
        const reply = (result: unknown) => Response.json({ ok: true, result })
        const context = () => ({ goal, fear, goals: [], fears: [] })
        switch (operation) {
          case "ping": return reply({ files, writer })
          case "consumer.projects.list": {
            const matches = records.filter(record => (payload.archived || record.path.startsWith("projects/"))
              && (!payload.session || record.sessions.some(session => session.id === payload.session)))
            return reply(payload.membersOnly ? matches.map(({ path, name, sessions }) => ({ path, name, sessions })) : matches)
          }
          case "consumer.projects.get": return reply(records.find(record => record.path === payload.path))
          case "consumer.work.list": return reply({
            states: [{ path, state }, { path: localPath, state: "active" }, { path: archive, state: "done" }],
            parked: state === "parked" ? [{ path, sessions: nativeScope }] : [],
          })
          case "consumer.work.change": {
            if (payload.path !== path || payload.expected !== state || payload.confirmed !== true)
              return reply({ rejected: "Work state changed; refresh Projects before acting" })
            state = payload.action === "park" ? "parked" : "active"
            return reply(state === "parked" ? { state, parked: { path, sessions: nativeScope }, shared: true } : { state })
          }
          case "consumer.context.get": return reply(context())
          case "consumer.context.change": {
            const line = { text: payload.value.custom, source: "owner" }
            if (payload.field === "goal") goal = line
            else fear = line
            return reply(context())
          }
          default: return Response.json({ ok: false, error: "Unexpected native operation" }, { status: 400 })
        }
      },
    })
    const reader = nativeProjectReader(files)
    expect(await reader(files, ["list", "--session", memberID, "--archived", "--json"], AbortSignal.timeout(1000))).toMatchObject({
      ok: true, data: { projects: [{ path }, { path: archive }] },
    })
    const connection = (host: string) => ({
      directory: join(scratch, host === home ? "home-startup-location" : "local-startup-location"),
      service: { url: core.url.origin, get auth() { return coreAuth } },
      watch: () => () => {},
      attribution: async () => ({
        sessionStatus: "known", projectStatus: "ok", projects: homeMembership ? [{ path, name: "Native example" }] : [],
      }),
      client: {
        rpc: () => ({
          projectRoot: async () => { throw Error("Native mode must not read the legacy project root") },
          get: async () => null,
        }),
        session: {
          list: async () => ({ data: [], cursor: {} }),
          get: async (input: { sessionID: string }) => {
            const { sessionID } = input
            lookups.push(`${host}/${sessionID}`)
            if (Object.keys(input).length !== 1) throw Error("Session lookup must address the service-wide SID")
            if (host === home && (homeOff || sessionID === unverifiedID)) throw Error("Home lookup unavailable")
            if (host === home && waitForHome) await homeGate.promise
            const known = host === home ? [homeID, remoteOnlyID].includes(sessionID)
              : sessionID !== remoteOnlyID && (sessionID !== homeID || homeOnLocal)
            if (!known) throw { _tag: "SessionNotFoundError", sessionID }
            return { id: sessionID, title: sessionID, location: { directory: join(scratch, `location-${sessionID}`) }, time: { created: 1 },
              agent: sessionID === memberID ? "Manager" : "captain-fixture" }
          },
          active: async () => host === "local" ? {
            [homeID]: { type: "running" }, [unverifiedID]: { type: "running" }, [unsharedID]: { type: "running" },
          } : {},
          interrupt: async ({ sessionID }: { sessionID: string }) => { interrupted.push(sessionID) },
          prompt: async ({ id, sessionID, text, delivery }: { id: string; sessionID: string; text: string; delivery: string }) => {
            prompts.push({ host, id, sessionID, delivery })
            return { id, sessionID, payload: { text } }
          },
        },
        form: { list: async () => ({ data: [] }) },
        permission: { request: { list: async () => ({ data: [] }) } },
        experimental: { job: { list: async () => [] } },
      },
    }) as unknown as Connection
    const localConn = connection("local"), homeConn = connection(home)
    // Use the bridge's production makeProjectSource entrypoint with only the Core transports replaced.
    const newBridge = () => {
      const inbox = aggregateInbox([
        { id: "local", label: "Local", discover: async () => localConn },
        { id: home, label: "Home", remote: true, discover: async () => homeConn },
      ])
      Object.assign(inbox.api, {
        list: async () => [], triageState: async () => [], unreadCounts: async () => ({}), readState: async () => [],
      })
      return createBridge({ inbox, forms: async () => ({ locations: async () => [], pending: async () => [] }) as never })
    }
    bridge = newBridge()
    let request = 0
    const ask = (method: string, params: unknown = {}, partial?: (response: BridgeResponse) => void) =>
      bridge!.handle({ id: String(++request), method, params }, partial)
    const captainID = identity(home, "session", homeID)
    const localCaptain = identity("local", "session", localID)
    const send = { path, sessionID: captainID, intent: "captain", text: "Continue", requestID: "once" }
    const blocked = { ok: false, error: { outcome: "not_started" } }

    expect(await ask("projects.preview")).toMatchObject({
      ok: true, result: expect.arrayContaining([expect.objectContaining({ path, name: "Native example", workState: "active" })]),
    })
    const partial = Promise.withResolvers<BridgeResponse>()
    const final = ask("projects.detail", { path }, partial.resolve)
    try {
      expect(await Promise.race([partial.promise, final])).toMatchObject({ ok: true, partial: true, result: {
        sessions: expect.arrayContaining([expect.objectContaining({ id: identity("local", "session", memberID) }), expect.objectContaining({ id: identity("unknown", "session", homeID) })]),
      } })
      expect(await ask("projects.detail", { path: localPath })).toMatchObject({ ok: true, result: {
        captain: { status: "resolved", sessionID: localCaptain },
      } })
    } finally { waitForHome = false; homeGate.resolve() }
    expect(await final).toMatchObject({ ok: true, result: {
      captain: { status: "resolved", sessionID: captainID }, workContext: { goal },
    } })

    expect(await ask("projects.followup", { ...send, intent: undefined })).toMatchObject(blocked)
    expect(await ask("projects.followup", { ...send, sessionID: identity("local", "session", homeID) })).toMatchObject(blocked)
    expect(await ask("projects.followup", { ...send, path: archive })).toMatchObject(blocked)
    homeMembership = false
    expect(await ask("projects.followup", send)).toMatchObject(blocked)
    homeMembership = true
    homeOnLocal = true
    expect(await ask("projects.followup", send)).toMatchObject(blocked)
    homeOnLocal = false
    homeOff = true
    expect(await ask("projects.followup", { ...send, path: localPath, sessionID: localCaptain })).toMatchObject(blocked)
    homeOff = false
    writer++
    expect(await ask("projects.followup", send)).toMatchObject(blocked)
    writer--
    coreAuth = { ...auth, password: "wrong-fixture-auth" }
    expect(await ask("projects.followup", send)).toMatchObject(blocked)
    coreAuth = auth
    expect(prompts).toEqual([])

    for (const [field, custom] of [["goal", "Owner goal"], ["fear", "Owner fear"]]) {
      expect(await ask("projects.context.change", { path, field, value: { custom } })).toMatchObject({
        ok: true, result: { [field!]: { text: custom, source: "owner" } },
      })
    }
    expect(await ask("projects.detail", { path })).toMatchObject({ ok: true, result: { workContext: { goal, fear } } })
    homeOnLocal = true
    lookups.length = 0
    const parked = { path, sessions: [identity("local", "session", unsharedID)] }
    expect(await ask("projects.work.change", { path, expected: "active", action: "park", confirmed: true })).toMatchObject({
      ok: true, result: { state: "parked", parked, warning: "Shared sessions were left running. Could not confirm all project agents stopped." },
    })
    expect(lookups.filter(key => key.endsWith(`/${unsharedID}`)).sort()).toEqual([`local/${unsharedID}`, `${home}/${unsharedID}`])
    expect(interrupted).toEqual([unsharedID])
    await bridge.close()
    bridge = newBridge()
    expect(await ask("snapshot")).toMatchObject({ ok: true, result: { parkedWork: [parked] } })
    homeOff = true
    expect(await ask("snapshot")).toMatchObject({ ok: true, result: { parkedWork: [{ path, sessions: [] }] } })
    homeOff = false
    expect(await ask("snapshot")).toMatchObject({ ok: true, result: { parkedWork: [parked] } })
    expect(interrupted).toEqual([unsharedID])
    expect(operations.filter(operation => operation === "consumer.work.change")).toHaveLength(1)
    homeOnLocal = false
    expect(await ask("projects.preview")).toMatchObject({
      ok: true, result: expect.arrayContaining([expect.objectContaining({ path, workState: "parked" })]),
    })
    expect(await ask("projects.followup", send)).toMatchObject({
      ok: false, error: { outcome: "not_started", message: expect.stringContaining("Bring back") },
    })
    expect(await ask("projects.work.change", { path, expected: "active", action: "resume", confirmed: true })).toMatchObject(blocked)
    expect(await ask("projects.work.change", { path, expected: "parked", action: "resume", confirmed: true })).toMatchObject({
      ok: true, result: { state: "active" },
    })
    const admitted = await ask("projects.followup", send)
    expect(admitted).toMatchObject({ ok: true, result: { status: "admitted" } })
    expect(await ask("projects.followup", send)).toMatchObject({ ok: true, result: admitted.ok && admitted.result })
    expect(await ask("projects.followup", { ...send, text: "Different body" })).toMatchObject(blocked)
    expect(await ask("projects.followup", { ...send, path: localPath, sessionID: localCaptain })).toMatchObject({ ok: true })
    expect(prompts).toEqual([
      { host: home, sessionID: homeID, id: expect.stringMatching(/^msg_/), delivery: "queue" },
      { host: "local", sessionID: localID, id: expect.stringMatching(/^msg_/), delivery: "queue" },
    ])
    expect(operations).toContain("consumer.work.change")
    expect(existsSync(trapMarker)).toBe(false)
    expect(existsSync(overlay)).toBe(false)
  } finally {
    homeGate.resolve()
    try { await bridge?.close() }
    finally {
      native?.stop(true)
      core.stop(true)
      for (const [key, value] of Object.entries(previous)) {
        if (value === undefined) delete process.env[key]
        else process.env[key] = value
      }
      await rm(scratch, { recursive: true, force: true })
    }
  }
})
