import { expect, test } from "bun:test"
import { Model, Provider, type Plugin } from "@opencode/plugin/effect"
import { Session } from "@opencode/schema/session"
import { SessionMessage } from "@opencode/schema/session-message"
import { Effect, Schema } from "effect"
import type { Delivery, MessageRecord } from "../src/inbox/model"
import { alternatives, providerStopAction, providerStopAdmission, stoppedTurn, stopReason } from "../src/idle/provider-stop"

const failed = { providerID: "opencode", id: "claude-opus-5-5" }
const replacement = { providerID: "claude-agent", id: "opus" }
const location = { directory: "/fixture" }
const error = { type: "provider.quota", message: "Your balance is empty. Add balance." }

const session = (patch: Partial<typeof Session.Info.Encoded> = {}) => Schema.decodeUnknownSync(Session.Info)({
  id: "ses_child", parentID: "ses_parent", projectID: "global", model: failed, outcome: "failed", cost: 0,
  tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
  time: { created: 1, updated: 9, busy: 5, idle: 9 }, location, ...patch,
})
const message = Schema.decodeUnknownSync(SessionMessage.Info)
const idle = (patch: Partial<typeof SessionMessage.Idle.Encoded> = {}) => message({
  type: "idle", id: "msg_idle", time: { created: 9 }, outcome: "failed", error, ...patch,
})
const assistant = (patch: Partial<typeof SessionMessage.Assistant.Encoded> = {}) => message({
  type: "assistant", id: "msg_assistant", agent: "build", model: failed, content: [], error,
  time: { created: 7, completed: 8 }, ...patch,
})
const model = (providerID: string, id: string, patch: Partial<typeof Model.Info.Type> = {}) => ({
  ...Model.Info.default(Provider.ID.make(providerID), Model.ID.make(id)), ...patch,
})

test("allows terminal quota, routing, auth and known account limits, including Claude Agent's banner", () => {
  for (const type of ["provider.quota", "provider.rate-limit", "provider.no-route", "provider.auth",
    "provider.free-limit", "provider.go-limit", "provider.go-access", "provider.chatgpt-limit",
    "provider.chatgpt-workspace-limit", "provider.budget-limit", "provider.model-budget-limit"]) {
    expect(stopReason({ type, message: "Fixture error." }), type).toBeDefined()
  }
  for (const type of ["unknown", "tool.execution", "provider.internal", "provider.transport", "provider.timeout",
    "provider.invalid-request", "provider.content-filter", "provider.unknown"]) {
    expect(stopReason({ type, message: "Fixture error." }), type).toBeUndefined()
  }
  expect(stopReason({ type: "provider.unknown", message: "You've hit your 5-hour limit · resets at 7pm." })).toBe("rate limit")
  expect(stopReason({ type: "provider.unknown", message: "Rate limit", status: 429 })).toBe("rate limit")
  expect(stopReason(error)).toBe("balance empty")
})

test("requires the matching terminal failed idle, not a retry or the previous execution", () => {
  const messages = [assistant(), idle()]
  expect(stoppedTurn(session(), messages)?.idleID).toBe(SessionMessage.ID.make("msg_idle"))
  expect(stoppedTurn(session({ time: { created: 1, updated: 10, busy: 10, idle: 9 } }), messages)).toBeUndefined()
  expect(stoppedTurn(session({ outcome: "succeeded" }), messages)).toBeUndefined()
  expect(stoppedTurn(session({ outcome: "interrupted" }), messages)).toBeUndefined()
  expect(stoppedTurn(session(), [assistant()])).toBeUndefined()
  expect(stoppedTurn(session(), [assistant(), idle({ time: { created: 4 } })])).toBeUndefined()
  expect(stoppedTurn(session(), [assistant(), idle({ error: { type: "tool.execution", message: "No." } })])).toBeUndefined()
})

test("uses the failed assistant's model; no-route before assistant creation uses the session model", () => {
  expect(stoppedTurn(session({ model: replacement }), [assistant(), idle()])?.model).toEqual(failed)
  expect(stoppedTurn(session(), [idle({ error: { type: "provider.no-route", message: "Model unavailable." } })])?.model).toEqual(failed)
})

test("finds the last short safe assistant activity and excludes prior turns and tool data", () => {
  const text = (value: string) => ({ type: "text" as const, text: value })
  expect(stoppedTurn(session(), [
    assistant({ content: [text("I checked https://fixture.invalid/private. More details.")] }),
    assistant({ content: [text("api_key=fixture-secret")] }), idle(),
  ])?.activity).toBe("I checked [link] More details.")
  expect(stoppedTurn(session(), [
    assistant({ time: { created: 3 }, content: [text("Details from the previous turn.")] }), assistant(), idle(),
  ])?.activity).toBe("No assistant activity recorded for this turn.")
  expect(stoppedTurn(session(), [assistant({ content: [{
    type: "tool", name: "grep", id: "fixture", time: { created: 7 },
    state: { status: "running", input: { token: "secret" }, metadata: {} },
  }] }), idle()])?.activity).toBe("Tool: grep")
})

test("offers one enabled conversational model per other provider, preferring the Claude Agent tier", () => {
  const catalog = [
    model("opencode", "gpt-other"),
    model("anthropic", "claude-opus-5-5"),
    model("openrouter", "anthropic/claude-sonnet"),
    model("third-party", "alias", { modelID: Model.ID.make("claude-opus-5") }),
    model("claude-agent", "sonnet"),
    model("claude-agent", "opus"),
    model("opencode-go", "disabled", { enabled: false }),
    model("opencode-go", "minimax"),
    model("openai", "transcribe", { type: "transcription" }),
    model("openai", "gpt", { type: "chat" }),
    model("last", "test"),
  ]
  expect(alternatives(catalog, failed)).toEqual([
    replacement, { providerID: "opencode-go", id: "minimax" }, { providerID: "openai", id: "gpt" },
  ])
  expect(alternatives([model("claude-agent", "opus"), model("openrouter", "claude-opus")], replacement)).toEqual([])
})

const label = "Switch to claude-agent/opus and continue"
const draft = { kind: "answer" as const, text: "", requestID: "answer" }
const record: MessageRecord = {
  messageID: "im_fixture", threadID: "im_fixture", sessionID: "ses_child", body: "Stopped", priority: "blocking",
  createdAt: 9, disposition: "open", revision: 1,
  publication: { body: "Stopped", priority: "blocking", requestID: "provider-stop:msg_idle" },
  providerStop: { idleID: "msg_idle", idleAt: 9, failedModel: failed, choices: [replacement] },
}

test("resolves only the selected authoritative choice; manual cards and follow-ups keep normal delivery", () => {
  expect(providerStopAction(record, { ...draft, choice: label })).toMatchObject({ kind: "switch", model: replacement })
  expect(providerStopAction(record, { ...draft, choice: "Retry" })).toMatchObject({ kind: "retry", model: failed })
  expect(providerStopAction(record, { ...draft, choice: "Stop" })).toMatchObject({ kind: "stop" })
  expect(providerStopAction(record, { ...draft, choice: null })).toMatchObject({ kind: "reply" })
  expect(() => providerStopAction(record, { ...draft, choice: "Switch to arbitrary/model and continue" })).toThrow("has changed")
  expect(providerStopAction({ ...record, providerStop: undefined }, { ...draft, choice: label })).toBeUndefined()
  expect(providerStopAction(record, { ...draft, kind: "followup" })).toBeUndefined()
})

test("switches before delivering, does not re-switch after admission, and never wakes on Stop", async () => {
  const effects: string[] = []
  let current = session()
  let messages: SessionMessage.Info[] = []
  let catalog = [model("claude-agent", "opus")]
  type Context = Parameters<Parameters<typeof Plugin.define>[0]["effect"]>[0]
  const ctx = {
    model: { list: () => Effect.sync(() => ({ data: catalog })) },
    session: {
      get: () => Effect.sync(() => current),
      context: () => Effect.sync(() => messages),
      switchModel: ({ model }: { model: typeof Model.Ref.Type }) => Effect.sync(() => { effects.push(`switch ${model.id}`) }),
    },
  } as unknown as Context
  const admit = providerStopAdmission(ctx, async payload => {
    effects.push(payload.text.split("\n")[0]!)
    return "admitted"
  })
  const payload: Delivery = {
    endpoint: "synthetic", delivery: "queue", sessionID: "ses_child", id: "msg_reply", text: "Inbox reply",
    description: "Human inbox reply", metadata: { source: "opencode-async-inbox", threadID: "im_fixture", messageID: "im_fixture", replyID: "msg_reply" },
    providerStop: providerStopAction(record, { ...draft, choice: label }),
  }
  const signal = AbortSignal.timeout(2000)
  expect(await admit(payload, signal)).toBe("admitted")
  expect(effects).toEqual(["switch opus", "Model switched to claude-agent/opus after a provider error. Continue where you stopped."])
  effects.length = 0
  current = session({ time: { created: 1, updated: 11, busy: 11, idle: 9 } })
  expect(await admit(payload, signal)).toBe("undeliverable")
  messages = [message({ type: "synthetic", id: payload.id, time: { created: 11 }, text: "Admitted earlier." })]
  expect(await admit(payload, signal)).toBe("admitted")
  expect(await admit({ ...payload, providerStop: providerStopAction(record, { ...draft, choice: "Stop" }) }, signal)).toBe("admitted")
  current = session()
  catalog = []
  expect(await admit(payload, signal)).toBe("undeliverable")
  expect(effects).toEqual([])
})
