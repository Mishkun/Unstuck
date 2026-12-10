import { Goal } from "@opencode/schema/goal"
import { Schema } from "effect"
import type { GoalOutcome, GoalVersion, ReadResult, ToolSetter } from "./rpc"

export const PREFIX = "session:"
export const TERMINAL_PREFIX = "terminal:"
export const TERMINAL_INDEX_PREFIX = "terminal-index:"
export const TERMINAL_LIMIT = 32
export const STORAGE_FIELD = "opencode.async-inbox.goal/v1" as const

export const GoalOutcomeSchema = Schema.Struct({
  headline: Schema.String,
  verified: Schema.Array(Schema.String),
  unconfirmed: Schema.Array(Schema.String),
  blocking: Schema.optionalKey(
    Schema.Struct({
      criterion: Schema.String,
      needed: Schema.String,
      from: Schema.String,
    }),
  ),
})

const SetterSchema = Schema.Struct({
  source: Schema.Literal("pj.workspace.server/goal.manage"),
  sessionID: Schema.String,
  messageID: Schema.String,
  toolCallID: Schema.String,
  setAt: Schema.Number,
})

const MetadataSchema = Schema.Struct({
  version: Schema.Literal(1),
  setter: Schema.NullOr(SetterSchema),
  outcome: Schema.optionalKey(Schema.Unknown),
})
const ReadResultSchema = Schema.Union([
  Schema.Struct({ kind: Schema.Literal("tool"), goal: Goal.State, setter: SetterSchema, outcome: Schema.optionalKey(Schema.Unknown) }),
  Schema.Struct({ kind: Schema.Literal("native"), goal: Goal.State, setter: Schema.Null, outcome: Schema.optionalKey(Schema.Unknown) }),
  Schema.Struct({ kind: Schema.Literal("legacy"), goal: Goal.State, outcome: Schema.optionalKey(Schema.Unknown) }),
])

const decodeGoal = Schema.decodeUnknownOption(Goal.State)
const decodeOutcome = Schema.decodeUnknownOption(GoalOutcomeSchema)
const decodeMetadata = Schema.decodeUnknownOption(MetadataSchema)
const decodeReadResult = Schema.decodeUnknownOption(ReadResultSchema)

export type Stored = {
  goal: Goal.State
  /** undefined is a legacy raw native value; null is a fork native-command value. */
  setter: ToolSetter | null | undefined
  outcome?: GoalOutcome
  validMetadata: boolean
}

const text = (value: unknown, maximum: number): value is string =>
  typeof value === "string" && value.trim().length > 0 && value.length <= maximum
const list = (value: unknown) =>
  Array.isArray(value) && value.length <= 40 && value.every(item => text(item, 4_000))

/** Publisher-compatible structural and size limits; invalid outcomes fall back to native reason. */
export function sanitizeOutcome(value: unknown): GoalOutcome | undefined {
  const outcome = Option_getOrUndefined(decodeOutcome(value)) as GoalOutcome | undefined
  if (!outcome || !text(outcome.headline, 2_000)) return undefined
  if (!list(outcome.verified) || !list(outcome.unconfirmed)) return undefined
  if (outcome.blocking && (
    !text(outcome.blocking.criterion, 4_000) ||
    !text(outcome.blocking.needed, 4_000) ||
    !text(outcome.blocking.from, 2_000)
  )) return undefined
  return outcome
}

export function readStored(value: unknown): Stored | undefined {
  const goal = Option_getOrUndefined(decodeGoal(value))
  if (!goal) return undefined
  if (!value || typeof value !== "object" || Array.isArray(value) || !Object.hasOwn(value, STORAGE_FIELD)) {
    return { goal, setter: undefined, validMetadata: true }
  }
  const metadata = Option_getOrUndefined(decodeMetadata((value as Record<string, unknown>)[STORAGE_FIELD]))
  if (!metadata) return { goal, setter: undefined, validMetadata: false }
  const outcome = sanitizeOutcome(metadata.outcome)
  return {
    goal,
    setter: metadata.setter as ToolSetter | null,
    ...(outcome ? { outcome } : {}),
    validMetadata: true,
  }
}

export function writeStored(
  goal: Goal.State,
  setter: ToolSetter | null | undefined,
  outcome?: GoalOutcome,
): Schema.Json {
  if (setter === undefined) return goal as Schema.Json
  const clean = sanitizeOutcome(outcome)
  return {
    ...goal,
    [STORAGE_FIELD]: {
      version: 1,
      setter,
      ...(clean ? { outcome: clean } : {}),
    },
  } as Schema.Json
}

export function resultFor(goal: Goal.State, setter: ToolSetter | null | undefined, outcome?: GoalOutcome): ReadResult {
  const clean = sanitizeOutcome(outcome)
  const extra = clean ? { outcome: clean } : {}
  if (setter === undefined) return { kind: "legacy", goal, ...extra }
  if (setter === null) return { kind: "native", goal, setter: null, ...extra }
  return { kind: "tool", goal, setter, ...extra }
}

export function attribution(stored: Stored): ReadResult | undefined {
  if (!stored.validMetadata) return undefined
  return resultFor(stored.goal, stored.setter, stored.outcome)
}

export function readResult(value: unknown): ReadResult | undefined {
  const result = Option_getOrUndefined(decodeReadResult(value)) as ReadResult | undefined
  if (!result) return undefined
  const outcome = sanitizeOutcome(result.outcome)
  const { outcome: _ignored, ...native } = result
  return { ...native, ...(outcome ? { outcome } : {}) } as ReadResult
}

export function terminalKey(sessionID: string, version: GoalVersion): string {
  return `${TERMINAL_PREFIX}${sessionID}:${version.goalID}:${version.status}:${version.updatedAt}`
}

export function terminalIndexKey(sessionID: string): string {
  return `${TERMINAL_INDEX_PREFIX}${sessionID}`
}

export function matches(goal: Goal.State | undefined, expected: GoalVersion | null): boolean {
  if (expected === null) return goal === undefined
  return goal?.id === expected.goalID && goal.status === expected.status && goal.updatedAt === expected.updatedAt
}

export function exact(goal: Goal.State, version: GoalVersion): boolean {
  return goal.id === version.goalID && goal.status === version.status && goal.updatedAt === version.updatedAt
}

export function monotonic(current: Goal.State, next: Goal.State): Goal.State {
  return next.updatedAt > current.updatedAt ? next : { ...next, updatedAt: current.updatedAt + 1 }
}

// Local alias keeps the storage helpers synchronous and avoids depending on core's KV utilities.
function Option_getOrUndefined<A>(option: { readonly _tag: "Some"; readonly value: A } | { readonly _tag: "None" }): A | undefined {
  return option._tag === "Some" ? option.value : undefined
}
