// macOS / OpenCode 2.4.3. All sessions, credentials, config and service state are disposable.
import assert from "node:assert/strict"
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import { join, resolve } from "node:path"
import { OpenCode } from "@opencode/client"
import { InboxRpc } from "../src/plugin/rpc"
import { GuardRpc } from "../src/idle/rpc"
import { nativeForms } from "../src/forms/native"

const start = Date.now()
const root = await mkdtemp(resolve(import.meta.dir, "../.idle-fixture-"))
const disabled = process.env.IDLE_DISABLED === "1"
const allFinals = process.env.IDLE_ALL_FINALS === "1"
const go = "minimax-m3.1-flash"
const local = "test-agent"
const final = "Sample fixture completed."
const questionText = "Which test target?"
let classified = 0
const fake = Bun.serve({ hostname: "127.0.0.1", port: 0, async fetch(request) {
  const body = await request.json()
  assert([go, local].includes(body.model))
  const transcript = JSON.stringify(body.messages)
  let text: string
  let tool: { name: string; arguments: string } | undefined
  if (body.model === go) {
    classified++
    text = transcript.includes("fixture target") ? "ask" :
      transcript.includes("fixture completed") ? "result" : "none"
  } else {
    // The agent answers a NEEDS_INFO reply by publishing its own follow-up
    // question into the same thread (a root message's ID is its thread ID).
    if (transcript.includes("NEEDS_INFO") && !body.messages.some((m: {role:string}) => m.role === "tool")) {
      const threadID = transcript.match(/inbox message (im_[0-9a-f]+)/)?.[1]
      assert(threadID)
      tool = { name: "inbox_publish", arguments: JSON.stringify({ requestID: "agent-follow-on",
        threadID, priority: "async", body: "Which test profile should I use for the next run?" }) }
    }
    text = transcript.includes("PAUSE_CASE") ? "Still waiting." :
      transcript.includes("NEEDS_INFO") ? "Posted a clarification in the thread." :
      transcript.includes("Human answer") || transcript.includes("NORMAL_RESULT") ? final :
      "## Decision needed\n\n**Which fixture target** do you choose? Options: `alpha` or `beta`."
    const manual = transcript.match(/MANUAL_(SAME|DIFFERENT)_(FYI|QUESTION)/)
    if (manual && !body.messages.some((m: {role:string}) => m.role === "tool")) {
      const threadID = transcript.match(/inbox message (im_[0-9a-f]+)/)?.[1]
      const kind = manual[2] === "FYI" ? "fyi" : "question"
      const brief = manual[1] === "SAME" ? final : "Earlier progress on the fixture."
      tool = { name: "inbox_publish", arguments: JSON.stringify({ requestID: "manual-fixture-post",
        threadID, priority: kind === "fyi" ? "info" : "async", body: final, card: { kind, brief } }) }
    }
    if (transcript.includes("NATIVE_QUESTION")) {
      const answer = body.messages.find((m: { role: string }) => m.role === "tool")
      if (!answer) {
        tool = { name: "question", arguments: JSON.stringify({ questions: [{
          header: "Target", question: questionText, options: [
            { label: "Alpha", description: "First target" }, { label: "Beta", description: "Second target" },
          ],
        }] }) }
      } else {
        assert(JSON.stringify(answer.content).includes("Alpha"), "Native form answer must reach the model")
        text = transcript.includes("NATIVE_QUESTION_REPEAT") ? questionText : final
      }
    }
  }
  const base = { id: "local", model: body.model, created: 1 }
  if (!body.stream) return Response.json({ ...base, object: "chat.completion",
    choices: [{ index: 0, message: { role: "assistant", content: text }, finish_reason: "stop" }] })
  const chunks = [
    { index: 0, delta: tool ? { role: "assistant", tool_calls: [{ index: 0, id: "call_followup", type: "function", function: tool }] } :
      { role: "assistant", content: text }, finish_reason: null },
    { index: 0, delta: {}, finish_reason: tool ? "tool_calls" : "stop" },
  ].map(c => `data: ${JSON.stringify({ ...base, object: "chat.completion.chunk", choices: [c] })}\n\n`)
  return new Response(chunks.join("") + "data: [DONE]\n\n", { headers: { "content-type": "text/event-stream" } })
} })

async function until<T>(name: string, probe: () => Promise<T | undefined>): Promise<T> {
  console.log(`Checking ${name} (${((Date.now() - start) / 1000).toFixed(1)}s)`)
  const end = Date.now() + 40000
  while (Date.now() < end) {
    const value = await probe()
    if (value !== undefined) return value
    await Bun.sleep(70)
  }
  throw Error(`Timed out: ${name}`)
}

let server: Bun.Subprocess | undefined
try {
  const env = { HOME: root, TMPDIR: root, PATH: process.env.PATH!, OPENCODE_DISABLE_UPDATE: "1",
    XDG_CONFIG_HOME: join(root, "config"), XDG_CACHE_HOME: join(root, "cache"), XDG_DATA_HOME: join(root, "data"),
    XDG_RUNTIME_DIR: join(root, "runtime"), XDG_STATE_HOME: join(root, "state"), INBOX_PROJECT_ROOT: root }
  for (const dir of [join(env.XDG_CONFIG_HOME, "opencode"), join(env.XDG_CACHE_HOME, "opencode"), env.XDG_RUNTIME_DIR]) await mkdir(dir, { recursive: true })
  await writeFile(join(env.XDG_CACHE_HOME, "opencode/models.json"), "{}")
  const provider = (id: string) => ({ npm: "@ai-sdk/openai-compatible", name: "Loopback fixture",
    options: { apiKey: "fixture", baseURL: `http://127.0.0.1:${fake.port}/v1` }, models: { [id]: { name: id } } })
  await writeFile(join(env.XDG_CONFIG_HOME, "opencode/opencode.json"), JSON.stringify({
    plugins: [{
      package: resolve(import.meta.dir, ".."),
      options: { projectRoot: root, idleHandoffTrustedDirectories: [root],
        ...(disabled ? { idleHandoff: false } : {}), ...(allFinals ? { idleHandoffAllFinals: true } : {}) },
    }],
    model: `local/${local}`, small_model: `local/${local}`, autoupdate: false, share: "disabled",
    enabled_providers: ["local", "opencode-go"], provider: { local: provider(local), "opencode-go": provider(go) },
  }))
  const portReservation = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response() })
  const port = portReservation.port!
  await portReservation.stop(true)
  const log = Bun.file(join(root, "service.log"))
  server = Bun.spawn(["sandbox-exec", "-p",
    `(version 1)(allow default)(deny network-outbound)(allow network-outbound (remote ip "localhost:${fake.port}"))`,
    Bun.which("opencode")!, "serve", "--hostname", "127.0.0.1", "--port", String(port), "--print-logs"],
    { cwd: root, env, stdout: log, stderr: log })
  const password = await until("private auth", async () => (await log.text()).match(/server password (\S+)/)?.[1])
  const client = OpenCode.make({ baseUrl: `http://127.0.0.1:${port}`,
    headers: { authorization: `Basic ${Buffer.from("opencode:" + password).toString("base64")}` } })
  const guard = client.rpc(GuardRpc), inbox = client.rpc(InboxRpc)
  const create = (title: string) => client.session.create({ title, location: { directory: root }, model: { providerID: "local", id: local } })
  const first = await create("Ask fixture"), second = await create("Result fixture"), control = await create("Untouched fixture")
  const requests = { signal: AbortSignal.timeout(180000), location: { directory: root } }
  try {
    const status = await until("guard registration", async () => guard.status({ sessionID: first.id }, requests).catch(() => undefined))
    assert.equal(status.enabled, !disabled)
  } catch (error) {
    console.error("Guard state", (await client.plugin.list({ location: { directory: root } })).data.find(p => p.id === "opencode-async-inbox")?.state)
    // Fixture-only diagnostics; never print authentication or request bodies.
    console.error((await log.text()).split("\n").filter(l => /plugin/i.test(l) && /error|fail/i.test(l) && !/password|authorization/i.test(l)).slice(-8).map(l => l.slice(0, 1200)))
    throw error
  }
  const observed: string[] = []
  void (async () => {
    try { for await (const event of client.event.subscribe({ signal: AbortSignal.timeout(60000) })) observed.push(event.type) }
    catch { /* private service teardown */ }
  })()
  await until("event stream", async () => observed.length ? true : undefined)
  if (!allFinals || disabled) await client.session.prompt({ sessionID: first.id, text: "Sample decision", delivery: "queue" })
  if (disabled) {
    await client.experimental.session.wait({ sessionID: first.id }, { signal: AbortSignal.timeout(20000) })
    // Let the idle/succeeded subscriptions run if a disabled implementation
    // accidentally registered them. The real model backend counts every call.
    await Bun.sleep(400)
    assert.equal(classified, 0)
    assert.deepEqual((await guard.status({ sessionID: first.id }, requests)).items, [])
    assert.equal((await client.session.context({ sessionID: first.id })).filter(m => m.type === "synthetic").length, 0)
    assert.equal((await inbox.list({}, requests)).items.length, 0)
    console.log(`PASS disabled: real owner ask, zero classifier calls/wakes/publications (${(Date.now()-start)/1000}s)`)
  } else if (allFinals) {
    const finished = (sessionID: string, label: string, exceptTurnID?: string) =>
      until(label, async () => (await guard.status({ sessionID }, requests)).items
        .find(item => item.turnID !== exceptTurnID && ["published", "resolved", "skipped"].includes(item.state)))
    const posts = async (sessionID: string) => (await inbox.list({ disposition: "all", limit: 100 }, requests)).items
      .filter(row => row.sessionID === sessionID)
    function expectFYI(row: Awaited<ReturnType<typeof posts>>[number]) {
      assert.equal(row.priority, "info")
      assert.equal(row.body, final)
      assert.deepEqual(row.card, { kind: "fyi", brief: final, origin: "capture" })
    }
    async function checkFinal(label: string, threaded: boolean, manual?: { same: boolean; kind: "fyi" | "question" }) {
      const session = await create(label)
      const text = manual ? `NORMAL_RESULT MANUAL_${manual.same ? "SAME" : "DIFFERENT"}_${manual.kind.toUpperCase()}` : "NORMAL_RESULT"
      const anchor = threaded ? await inbox.publish({ sessionID: session.id, requestID: "anchor",
        priority: "async", body: "Which test run?" }, requests) : undefined
      if (anchor) {
        const reply = await inbox.reply({ messageID: anchor.messageID, requestID: "fixture-reply", kind: "answer", text }, requests)
        assert.equal(reply.status, "admitted")
      } else {
        await client.session.prompt({ sessionID: session.id, text, delivery: "queue" })
      }
      await finished(session.id, label)
      const rows = (await posts(session.id)).filter(row => row.messageID !== anchor?.messageID)
      const captures = rows.filter(row => (row.card?.kind === "fyi" || row.card?.kind === "question") && row.card.origin === "capture")
      assert.equal(captures.length, manual?.same ? 0 : 1, `${label}: captured finals`)
      const captured = captures[0]
      if (captured) {
        expectFYI(captured)
        assert.equal(captured.threadID, anchor?.threadID ?? captured.messageID)
      }
      const manualRow = rows.find(row => (row.card?.kind === "fyi" || row.card?.kind === "question") && !row.card.origin)
      assert.equal(manualRow?.card?.kind, manual?.kind)
      if (manualRow) assert.equal(manualRow.threadID, anchor?.threadID ?? manualRow.messageID)
      assert.equal(rows.length, captures.length + Number(!!manual))
    }
    async function checkRepeat() {
      const session = await create("Independent requests with the same final")
      await client.session.prompt({ sessionID: session.id, text: "NORMAL_RESULT first run", delivery: "queue" })
      const initial = await finished(session.id, "first standalone final")
      assert.equal(initial.state, "published")
      await client.session.prompt({ sessionID: session.id, text: "NORMAL_RESULT second run", delivery: "queue" })
      const next = await finished(session.id, "second standalone final with the same text", initial.turnID)
      const rows = await posts(session.id)
      assert.equal(next.state, "published")
      assert.equal(rows.length, 2)
      assert.equal(new Set(rows.map(row => row.threadID)).size, 2)
      rows.forEach(expectFYI)
    }
    async function checkNative(same: boolean) {
      const label = same ? "native question repeated verbatim" : "distinct final after native answer"
      const session = await create(label)
      await client.session.prompt({ sessionID: session.id,
        text: same ? "NORMAL_RESULT NATIVE_QUESTION_REPEAT" : "NORMAL_RESULT NATIVE_QUESTION", delivery: "queue" })
      const native = nativeForms(client)
      const form = await until(`${label}: native form`, async () => (await native.list(root)).find(f => f.sessionID === session.id))
      await native.reply(form, { [form.fields[0]!.key]: "Alpha" })
      const completed = await finished(session.id, label)
      const rows = await posts(session.id)
      assert.equal(completed.state, same ? "skipped" : "published")
      assert.equal(rows.length, same ? 0 : 1)
      rows.forEach(expectFYI)
    }
    const results = await Promise.allSettled([checkRepeat(), checkNative(true), checkNative(false), ...[false, true].flatMap(threaded => {
      const scope = threaded ? "reply thread" : "standalone"
      return [
        checkFinal(`${scope}: ordinary final`, threaded),
        checkFinal(`${scope}: identical FYI`, threaded, { same: true, kind: "fyi" }),
        checkFinal(`${scope}: identical question`, threaded, { same: true, kind: "question" }),
        checkFinal(`${scope}: distinct FYI`, threaded, { same: false, kind: "fyi" }),
        checkFinal(`${scope}: distinct question`, threaded, { same: false, kind: "question" }),
      ]
    })])
    const failures = results.flatMap(result => result.status === "rejected" ? [result.reason] : [])
    if (failures.length) throw new AggregateError(failures, "Strict all-finals regression")

    const outside = join(root, "unapproved")
    await mkdir(outside)
    const child = await client.session.create({ title: "Child fixture", parentID: control.id,
      location: { directory: root }, model: { providerID: "local", id: local } })
    const unapproved = await client.session.create({ title: "Unapproved fixture",
      location: { directory: outside }, model: { providerID: "local", id: local } })
    await Promise.all([[child.id, "NORMAL_RESULT"], [unapproved.id, "NORMAL_RESULT"], [control.id, "Stop."]]
      .map(async ([sessionID, text]) => {
        await client.session.prompt({ sessionID, text, delivery: "queue" })
        await client.experimental.session.wait({ sessionID }, { signal: AbortSignal.timeout(20000) })
      }))
    assert.equal((await guard.status({ sessionID: unapproved.id }, { ...requests, location: { directory: outside } })).enabled, false)
    for (const sid of [unapproved.id, child.id, control.id]) {
      assert.deepEqual((await guard.status({ sessionID: sid }, requests)).items, [])
    }
    const gated = [control.id, unapproved.id, child.id]
    assert(!(await inbox.list({ disposition: "all", limit: 100 }, requests)).items.some(row => gated.includes(row.sessionID)))
    assert.equal(classified, 0)
    console.log(`PASS strict: standalone and threaded finals, current-execution duplicates, repeated independent finals, native repeat and post-answer FYI, eligibility gates, zero classifier calls (${(Date.now()-start)/1000}s)`)
  } else {
  async function settled(sid: string, state: string, kind?: string) {
    try {
      return await until(`guard ${state}`, async () => (await guard.status({ sessionID: sid }, requests)).items
        .find(i => i.state === state && (!kind || i.kind === kind)))
    } catch (error) {
      const current = await client.session.get({ sessionID: sid })
      const context = await client.session.context({ sessionID: sid })
      console.error("Fixture diagnostic", current.location, current.outcome, current.time, context.map(m => m.type === "assistant" ? [m.type,m.finish,m.time] : m.type),
        (await guard.status({ sessionID: sid }, requests)).items.map(i => [i.state, i.reason]), { classified })
      console.error((await log.text()).split("\n").filter(l => l.includes("idle-handoff:")).slice(-8))
      console.error("Observed events", [...new Set(observed)])
      throw error
    }
  }
  const promptSynthetics = async (sid: string) => (await client.session.context({ sessionID: sid }))
    .filter(m => m.type === "synthetic" && m.metadata?.source === "opencode-idle-handoff").length
  // (a) An unanswered ask is published directly: first-sentence title, full
  // message in the capture card, no corrective prompt in the transcript.
  assert.equal((await settled(first.id, "published", "ask")).kind, "ask")
  const askRows = (await inbox.list({ disposition: "all" }, requests)).items.filter(r => r.sessionID === first.id)
  assert.equal(askRows.length, 1)
  const ask = askRows[0]!
  assert.equal(ask.priority, "async")
  assert.equal(ask.body, "Which fixture target do you choose?")
  assert.equal(ask.card?.kind, "question")
  assert(ask.card?.kind === "question" && ask.card.origin === "capture" && ask.card.brief.startsWith("## Decision needed"))
  assert.equal(await promptSynthetics(first.id), 0)
  // (c) A reply to the captured item reaches the session; its result is
  // captured in the same thread as an info update.
  const askReply = await inbox.reply({ messageID: ask.messageID, requestID: "capture-answer", kind: "answer", text: "Use sample target" }, requests)
  assert.equal(askReply.status, "admitted")
  await until("reply admitted to the session", async () => (await client.session.context({ sessionID: first.id }))
    .some(m => m.type === "synthetic" && m.metadata?.replyID === askReply.id) || undefined)
  await settled(first.id, "published", "result")
  const askThread = (await inbox.history({ threadID: ask.threadID }, requests)).items
  const askResult = askThread.filter(r => !r.activity && r.priority === "info")
  assert.equal(askResult.length, 1)
  assert.equal(askResult[0]!.body, "Sample fixture completed.")
  assert(askResult[0]!.card?.kind === "fyi" && askResult[0]!.card.origin === "capture")
  assert.equal(await promptSynthetics(first.id), 0)
  const question = await inbox.publish({ sessionID: second.id, requestID: "fixture-question", priority: "async", body: "Which test target?" }, requests)
  const receipt = await inbox.reply({ messageID: question.messageID, requestID: "fixture-answer", kind: "answer", text: "Use sample target" }, requests)
  assert.equal(receipt.status, "admitted")
  const item = await settled(second.id, "published", "result")
  assert.deepEqual(item.replies, [{ threadID: question.threadID, replyID: receipt.id }])
  const history = await inbox.history({ threadID: question.threadID }, requests)
  assert.equal(history.items.filter(r => !r.activity && r.priority === "info" && r.card?.kind === "fyi" && r.card.origin === "capture").length, 1)
  assert(history.items.some(r => r.activity?.type === "reply" && r.activity.reply.id === receipt.id && r.activity.reply.status === "admitted"))
  const paused = await create("Awaiting update fixture")
  const pendingQuestion = await inbox.publish({ sessionID: paused.id, requestID: "pause", priority: "async", body: "Which test run?" }, requests)
  await inbox.reply({ messageID: pendingQuestion.messageID, requestID: "pause-answer", kind: "answer", text: "PAUSE_CASE" }, requests)
  await until("private record of reply without an update", async () =>
    (await guard.status({ sessionID: paused.id }, requests)).items.find(r => r.state === "awaiting-result"))
  assert(!(await inbox.history({ threadID: pendingQuestion.threadID }, requests)).items.some(r => r.priority === "info"))
  assert.equal(await promptSynthetics(paused.id), 0)
  // (b) The agent published in this turn: no capture is added.
  const needsInfo = await create("Clarification fixture")
  const clarify = await inbox.publish({ sessionID: needsInfo.id, requestID: "clarify", priority: "async", body: "Which test run?" }, requests)
  await inbox.reply({ messageID: clarify.messageID, requestID: "clarify-answer", kind: "answer", text: "NEEDS_INFO" }, requests)
  await until("agent published an actionable handoff, not a result", async () =>
    (await guard.status({ sessionID: needsInfo.id }, requests)).items.find(r => r.state === "resolved" && r.evidence === "same-thread question posted; result not confirmed")).catch(async error => {
      console.error("Clarification fixture status", await guard.status({ sessionID: needsInfo.id }, requests))
      throw error
    })
  const clarifications = (await inbox.history({ threadID: clarify.threadID }, requests)).items.filter(r => !r.activity)
  assert.deepEqual(clarifications.map(r => r.body).sort(), ["Which test profile should I use for the next run?", "Which test run?"])
  assert(!clarifications.some(r => r.card?.kind === "fyi" || r.card?.kind === "question"))
  assert.equal(await promptSynthetics(needsInfo.id), 0)
  // The same final message already captured earlier is not captured again.
  const repeat = await create("Repeated ask fixture")
  await client.session.prompt({ sessionID: repeat.id, text: "Sample decision", delivery: "queue" })
  await settled(repeat.id, "published", "ask")
  await client.session.prompt({ sessionID: repeat.id, text: "Sample decision once more", delivery: "queue" })
  await until("repeated ask skipped", async () =>
    (await guard.status({ sessionID: repeat.id }, requests)).items.find(i => i.state === "skipped"))
  assert.equal((await inbox.list({ disposition: "all" }, requests)).items.filter(r => r.sessionID === repeat.id).length, 1)
  assert.equal((await client.session.context({ sessionID: control.id })).length, 0)
  const normal = await create("Normal result")
  await client.session.prompt({ sessionID: normal.id, text: "NORMAL_RESULT", delivery: "queue" })
  await until("normal result ignored", async () =>
    (await guard.status({ sessionID: normal.id }, requests)).items.find(i => i.state === "skipped"))
  assert.equal((await client.session.context({ sessionID: normal.id })).filter(m => m.type === "synthetic").length, 0)
  assert.equal((await inbox.list({}, requests)).items.filter(i => i.sessionID === normal.id).length, 0)
  // An installed plugin at a descendant location does not inherit approval to
  // classify that location's turns. Verify against a real completed decision ask.
  const outside = join(root, "unapproved")
  await mkdir(outside)
  const unapproved = await client.session.create({ title: "Not approved", location: { directory: outside }, model: { providerID: "local", id: local } })
  const callsBefore = classified
  await client.session.prompt({ sessionID: unapproved.id, text: "Sample decision", delivery: "queue" })
   await client.experimental.session.wait({ sessionID: unapproved.id }, { signal: AbortSignal.timeout(20000) })
  await client.session.prompt({ sessionID: control.id, text: "Stop.", delivery: "queue" })
   await client.experimental.session.wait({ sessionID: control.id }, { signal: AbortSignal.timeout(20000) })
  assert.equal(classified, callsBefore)
  for (const sid of [unapproved.id, control.id]) assert.deepEqual((await guard.status({ sessionID: sid }, requests)).items, [])
  console.log(`PASS private plugin: durable idle, Go route (loopback fixture), ask and result captured directly with first-sentence titles and no prompt, reply reaches the session, agent publication and repeated capture suppressed, private missing-result state, explicit stop and unapproved location untouched (${(Date.now()-start)/1000}s)`)
  }
} finally {
  server?.kill()
  if (server) await server.exited
  await fake.stop(true)
  await rm(root, { recursive: true, force: true })
}
