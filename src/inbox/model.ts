import { createHash } from "node:crypto"
import type { Card } from "./cards"
import { ATTACHMENT_ANCHOR, imageMetadata, type ReplyImage } from "../replies/images"
import type { ReviewRun } from "../review/registry"
import type { ProviderStop, ProviderStopAction } from "../idle/provider-stop"
import type { BundleAnswer } from "../forms/bundle"
export type { Card, Evidence, GoalCard, GoalOutcome } from "./cards"

export const priorities = ["blocking", "async", "ack", "info"] as const
export const dispositions = ["open", "answered", "acknowledged", "expired"] as const
export type Priority = typeof priorities[number]
export type Disposition = typeof dispositions[number]
export type Publish = { requestID: string; threadID?: string; priority: Priority; body: string; card?: Card }
export type Patch = { body?: string; priority?: Priority; disposition?: "expired"; expectedRevision?: number; card?: Card }
export type Message = {
  messageID: string; threadID: string; sessionID: string; createdAt: number
  body: string; priority: Priority; disposition: Disposition; revision: number; card?: Card
}
export type ReplyKind = "answer" | "followup"
// Omitted on ordinary/legacy replies; null is the decision's custom-answer option.
export type Draft = { kind: ReplyKind; text: string; requestID: string; choice?: string | null; images?: ReplyImage[] }
export type Receipt = { at: number; author: string }
export type Reply = Draft & { id: string; author: string; at: number; revision: number; wording: string; status: "pending" | "admitted" | "undeliverable"; deliveredAt?: number }
export type Delivery = { endpoint: "synthetic" | "prompt"; images?: ReplyImage[]; sessionID: string; id: string; text: string; description: string; delivery: "queue"; providerStop?: ProviderStopAction; metadata: { source: string; threadID: string; messageID: string; replyID: string; checklistProgressText?: string } }
export type SavedReply = Reply & { delivery: Delivery; checklistSend?: { text: string; fingerprint?: string }; questionSend?: BundleAnswer[] }
export type HistoryReply = Omit<Reply, "images"> & { images?: ReturnType<typeof imageMetadata>[]; questionBundle?: true }
export type ChecklistStepChange =
  | { kind: "renamed"; index: number; from: string; to: string }
  | { kind: "added" | "removed"; index: number; label: string }
type ChecklistStepEdit = { at: number; revision: number; changes?: ChecklistStepChange[] }
export type MessageRecord = Message & {
  reviewRun?: ReviewRun
  projectSettlement?: SettlementBinding
  providerStop?: ProviderStop
  publication: Publish; privateDrafts?: Record<string, Draft>; receipt?: Receipt; replies?: SavedReply[]
  checklistProgress?: { id: string; state: "open" | "done" | "unable"; note?: string }[]
  checklistStepEdits?: ChecklistStepEdit[]
}
export type SettlementBinding = { root: string; path: string; target: string }
export type Attribution = { title: string; projects: { path: string; name: string }[]; projectStatus: "ok" | "unavailable"; sessionStatus: "known" | "missing" | "unavailable" }
export type ReplyPreview = Pick<HistoryReply, "id" | "requestID" | "kind" | "text" | "choice" | "at" | "revision" | "status" | "deliveredAt" | "images" | "questionBundle"> & { truncated?: boolean }
export type Row = Message & Attribution & { replyPreview?: ReplyPreview[] }
export type HistoryRow = Row & { activity?: { type: "reply"; reply: HistoryReply } | { type: "receipt"; receipt: Receipt } |
  ({ type: "checklist_steps_updated" } & ChecklistStepEdit) }
export type Page<T> = { items: T[]; next?: string }
export type List = { priority?: Priority; disposition?: Disposition | "all"; project?: string; cursor?: string; limit?: number }
export interface RecordStore {
  get(messageID: string): Promise<MessageRecord | undefined>
  set(record: MessageRecord): Promise<void>
  all(): AsyncIterable<MessageRecord>
}
export function publicationID(sessionID: string, requestID: string) {
  return "im_" + createHash("sha256").update(JSON.stringify([sessionID, requestID])).digest("hex")
}
// Whitelist the resource view: storage extensions (including private drafts) stay private.
export function publicMessage(r: MessageRecord): Message {
  const { messageID, threadID, sessionID, createdAt, body, priority, disposition, revision } = r
  return { messageID, threadID, sessionID, createdAt, body, priority, disposition, revision, ...(r.card ? { card: r.card } : {}) }
}
export function replyDisplay(reply: SavedReply): Pick<HistoryReply, "text" | "questionBundle"> {
  const { text } = reply
  if (!reply.questionSend) return { text }
  // Older bundle replies saved a heading plus unlabeled lines. Recover the
  // exact pairs from the original delivery, which also preserves multiline answers.
  if (text.startsWith("Partial answers\n\n") || text.startsWith("Question bundle complete\n\n")) {
    const prefix = `Human ${reply.kind === "answer" ? "answer" : "follow-up"} to inbox message ${reply.delivery.metadata.messageID}:\n${reply.wording}\n\n`
    if (reply.delivery.text.startsWith(prefix)) {
      try {
        const { answers } = JSON.parse(reply.delivery.text.slice(prefix.length))
        if (Array.isArray(answers) && answers.length && answers.every(item =>
          typeof item?.question === "string" && typeof item?.answer === "string"))
          return { questionBundle: true, text: answers.map(item => `${item.question}: ${item.answer}`).join("\n\n") }
      } catch {
        // Keep the saved display text if the old delivery is unreadable.
      }
    }
  }
  return { text, questionBundle: true }
}
// Display-only list context, not a draft or delivery receipt. Bound both count
// and text; full history remains the authority. Never spread a storage reply.
export function replyPreview(r: MessageRecord): ReplyPreview[] {
  return (r.replies ?? []).slice(-8).map(reply => {
    const display = replyDisplay(reply)
    const text = display.text.slice(0, 4096)
    const limit = reply.images?.[0]?.id === undefined ? 4 : text.split(ATTACHMENT_ANCHOR).length - 1
    const images = reply.images?.slice(0, limit).map(imageMetadata)
    return {
      id: reply.id, requestID: reply.requestID, kind: reply.kind,
      ...display, text, at: reply.at, revision: reply.revision, status: reply.status,
      ...(reply.deliveredAt !== undefined ? {deliveredAt: reply.deliveredAt} : {}),
      ...(reply.choice !== undefined ? {choice: reply.choice} : {}),
      ...(display.text.length > 4096 ? {truncated: true} : {}),
      ...(images?.length ? {images} : {}),
    }
  })
}
