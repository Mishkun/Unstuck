import { z } from "zod"
import type { Priority } from "./model"
import { bundleQuestions, isQuestionBundle } from "../forms/bundle"

const words = (max: number) => z.string().min(1).max(max).regex(/\S/u, "Must contain text")
const evidence = z.strictObject({
  kind: z.enum(["image", "video", "mermaid"]),
  caption: words(240),
  source: words(8192),
})
const base = { brief: words(16000), evidence: z.array(evidence).max(8).optional() }
const choice = z.strictObject({ label: words(100), consequence: words(800) })
const step = z.strictObject({ id: words(80).refine(id => id.trim() === id, "Step IDs must not have surrounding whitespace"), label: words(320) })
export const goalOutcomeSchema = z.strictObject({
  headline: words(2000),
  verified: z.array(words(4000)).max(40),
  unconfirmed: z.array(words(4000)).max(40),
  blocking: z.strictObject({ criterion: words(4000), needed: words(4000), from: words(2000) }).optional(),
})
const goalCard = z.strictObject({
  kind: z.literal("goal"), ...base, brief: base.brief.optional(),
  status: z.enum(["paused", "complete"]),
  goalID: words(256),
  objective: words(16000),
  reason: words(16000).optional(),
  outcome: goalOutcomeSchema.optional(),
})
const unique = (values: string[]) => new Set(values.map(value => value.trim())).size === values.length

// `origin: "capture"` marks a session's final message that the idle handoff
// published on the session's behalf. Agents cannot set it (see agentCardSchema).
const captured = { origin: z.literal("capture").optional() }
const cards = <M extends z.ZodRawShape>(marker: M) => [
  z.strictObject({ kind: z.literal("decision"), ...base, recommendation: words(2000),
    choices: z.array(choice).min(2).max(8).refine(rows => unique(rows.map(c => c.label)), "Duplicate decision label") }),
  z.strictObject({ kind: z.literal("decision"), ...base, questions: bundleQuestions }),
  z.strictObject({ kind: z.literal("question"), ...base, ...marker }),
  z.strictObject({ kind: z.literal("fyi"), ...base, ...marker }),
  z.strictObject({ kind: z.literal("review"), ...base, url: z.url({ protocol: /^https?$/ }).max(2048)
    .refine(value => {
      const url = URL.canParse(value) ? new URL(value) : undefined
      return url !== undefined && !url.username && !url.password
    }, "Review links must not include credentials") }),
  z.strictObject({ kind: z.literal("checklist"), ...base,
    steps: z.array(step).min(1).max(40).refine(rows => unique(rows.map(s => s.id)), "Duplicate checklist step ID") }),
  goalCard,
] as const
export const cardSchema = z.union(cards(captured))
/** The agent-facing tool schema has no capture marker. */
export const agentCardSchema = z.union(cards({}))

export type Evidence = z.infer<typeof evidence>
export type GoalOutcome = z.infer<typeof goalOutcomeSchema>
export type GoalCard = z.infer<typeof goalCard>
export type Card = z.infer<typeof cardSchema>

/** Validate the merged message, not each supplied patch property in isolation. */
export function validateCard(card: Card | undefined, priority: Priority, body: string) {
  if (!card) return
  cardSchema.parse(card)
  if (body.length > 360 || /[\r\n]/.test(body)) throw Error("A card needs a single-line ask of up to 360 characters")
  const allowed: Priority[] = isQuestionBundle(card) ? ["async"] : card.kind === "fyi" ? ["info"] :
    card.kind === "review" ? ["info", "ack"] :
    card.kind === "goal" ? [card.status === "paused" ? "blocking" : "info"] : ["async", "blocking"]
  if (!allowed.includes(priority)) throw Error(`${card.kind} ${card.kind === "goal" ? card.status + " " : ""}card requires priority ${allowed.join(" or ")}`)
}
