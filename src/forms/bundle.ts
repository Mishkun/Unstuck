import { z } from "zod"
import type { Card } from "../inbox/cards"
import type { MessageRecord } from "../inbox/model"

const words = (max: number) => z.string().min(1).max(max).regex(/\S/u)
const key = z.string().regex(/^[A-Za-z0-9][A-Za-z0-9_-]{0,79}$/)
const unique = (values: string[]) => new Set(values).size === values.length
const option = z.strictObject({ value: words(100), label: words(100), description: words(800).optional() })
const question = z.strictObject({
  key, title: words(320), description: words(4000).optional(), required: z.boolean().optional(),
  options: z.array(option).min(2).max(4)
    .refine(rows => unique(rows.map(row => row.value)) && unique(rows.map(row => row.label.trim())), "Duplicate question option").optional(),
})
export const bundleQuestions = z.array(question).min(1).max(12)
  .refine(questions => unique(questions.map(q => q.key)), "Duplicate question key")
const answer = z.strictObject({ key, value: words(4000), custom: z.literal(true).optional() })
export const bundleTarget = z.strictObject({ messageID: words(256) })
export const bundleSend = bundleTarget.extend({
  revision: z.number().int().positive(),
  requestID: words(256),
  answers: z.array(answer).min(1).max(12).refine(rows => unique(rows.map(row => row.key)), "Duplicate question answer"),
})
export const bundleView = z.strictObject({
  revision: z.number().int().positive(),
  disposition: z.enum(["open", "answered", "acknowledged", "expired"]),
  answers: z.array(answer.extend({
    status: z.enum(["pending", "admitted", "undeliverable"]),
    deliveredAt: z.number().int().nonnegative().optional(),
  })).max(12),
})
export type BundleSend = z.infer<typeof bundleSend>
export type BundleAnswer = z.infer<typeof answer>
export type BundleView = z.infer<typeof bundleView>
export class QuestionBundleRejected extends Error {}
export function isQuestionBundleRejected(error: unknown) {
  return error instanceof QuestionBundleRejected ||
    (typeof error === "object" && error !== null && "type" in error && error.type === "question_bundle_rejected")
}

export function isQuestionBundle(card: Card | undefined): card is Extract<Card, { questions: unknown }> {
  return card?.kind === "decision" && "questions" in card
}

export function questionBundle(record: MessageRecord): BundleView {
  if (!isQuestionBundle(record.card)) throw new QuestionBundleRejected("This message has no question bundle")
  const answers = new Map<string, BundleView["answers"][number]>()
  for (const reply of record.replies ?? []) {
    if (reply.status === "undeliverable" && reply.revision !== record.revision) continue
    for (const answer of reply.questionSend ?? []) answers.set(answer.key, {
      ...answer, status: reply.status,
      ...(reply.status === "admitted" ? { deliveredAt: reply.deliveredAt ?? reply.at } : {}),
    })
  }
  return {
    revision: record.revision, disposition: record.disposition,
    answers: record.card.questions.flatMap(q => {
      const answer = answers.get(q.key)
      return answer ? [answer] : []
    }),
  }
}
