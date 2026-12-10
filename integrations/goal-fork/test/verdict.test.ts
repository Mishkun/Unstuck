import { expect, test } from "bun:test"
import { parseVerdict } from "../src/goal"
import { readResult, readStored, STORAGE_FIELD } from "../src/state"

const outcome = {
  headline: "Blocked outcome",
  verified: [],
  unconfirmed: ["remaining"],
  blocking: { criterion: "criterion", needed: "input", from: "user" },
}

test("valid terminal verdicts retain reviewer-authored blocking outcomes", () => {
  for (const verdict of ["blocked", "paused"] as const) {
    expect(parseVerdict(JSON.stringify({ verdict, reason: "reason", outcome }))).toEqual({ verdict, reason: "reason", outcome })
  }
  expect(parseVerdict(JSON.stringify({ verdict: "done", reason: "done", outcome: {
    headline: "Complete", verified: ["check"], unconfirmed: [],
  } }))).toMatchObject({ verdict: "done", outcome: { headline: "Complete" } })
})

test("missing or invalid structured outcome never changes a valid native verdict", () => {
  expect(parseVerdict(JSON.stringify({ verdict: "done", reason: "native evidence" }))).toEqual({
    verdict: "done", reason: "native evidence",
  })
  expect(parseVerdict(JSON.stringify({ verdict: "done", reason: "native evidence", outcome: {
    headline: "x".repeat(2001), verified: [], unconfirmed: [],
  } }))).toEqual({ verdict: "done", reason: "native evidence" })
  expect(parseVerdict(JSON.stringify({ verdict: "blocked", reason: "native blocker", outcome: {
    headline: "Missing blocking", verified: [], unconfirmed: [],
  } }))).toEqual({ verdict: "blocked", reason: "native blocker" })
})

test("old invalid outcome is stripped without invalidating setter attribution", () => {
  const goal = {
    id: "goal", objective: "objective", status: "paused", rounds: 0,
    maxRounds: 50, boot: "boot", updatedAt: 1,
  } as const
  const setter = {
    source: "pj.workspace.server/goal.manage", sessionID: "ses_setter",
    messageID: "msg", toolCallID: "call", setAt: 1,
  } as const
  const stored = readStored({
    ...goal,
    [STORAGE_FIELD]: { version: 1, setter, outcome: { headline: " ", verified: [], unconfirmed: [] } },
  })!
  expect(stored.setter).toEqual(setter)
  expect(stored.outcome).toBeUndefined()
  expect(stored.validMetadata).toBe(true)
  const retained = readResult({ kind: "tool", goal, setter, outcome: { headline: "x".repeat(2001), verified: [], unconfirmed: [] } })
  expect(retained).toEqual({ kind: "tool", goal, setter })
})

test("outcome limits reject blank and oversized fields", () => {
  expect(parseVerdict(JSON.stringify({ verdict: "paused", reason: "pause", outcome: {
    ...outcome, verified: Array.from({ length: 41 }, () => "check"),
  } }))).toEqual({ verdict: "paused", reason: "pause" })
  expect(parseVerdict(JSON.stringify({ verdict: "paused", reason: "pause", outcome: {
    ...outcome, blocking: { ...outcome.blocking, needed: " " },
  } }))).toEqual({ verdict: "paused", reason: "pause" })
})
