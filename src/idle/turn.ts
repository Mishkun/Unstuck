import type { Session } from "@opencode/schema/session"
import type { SessionMessage } from "@opencode/schema/session-message"

export const source = "opencode-idle-handoff"
export type ReplyRef = { threadID: string; replyID: string }
export type Turn = {
  id: string; sessionID: string; since: number; finalText: string
  replies: ReplyRef[]; reminderFor?: string; reminderInputID?: string; nativeQuestion: boolean; stopped: boolean
  repeatsNativeQuestion?: boolean
}

/** Successful terminal assistant message in the current execution only. Never
 * treat a queued inbox reply, a tool call, or an earlier completed turn as a result. */
export function completedTurn(session: typeof Session.Info.Encoded, messages: readonly (typeof SessionMessage.Info.Encoded)[]): Turn | undefined {
  if (session.parentID || session.outcome !== "succeeded" || !session.time.idle ||
      (session.time.busy ?? 0) > session.time.idle || session.time.archived) return
  const idle = messages.at(-1)
  if (idle?.type !== "idle" || idle.outcome !== "succeeded") return
  const end = messages.length - 1
  const last = messages[end - 1]
  if (last?.type !== "assistant" || !last.time.completed || last.error || last.finish !== "stop") return
  let start = end - 2
  while (start >= 0 && messages[start]?.type === "assistant") start--
  const inputs = []
  for (let i = start; i >= 0; i--) {
    const m = messages[i]!
    if (m.type !== "user" && m.type !== "synthetic") break
    inputs.push(m)
  }
  if (!inputs.length) return
  const finalText = last.content.filter(c => c.type === "text").map(c => c.text).join("\n").trim()
  const replies: ReplyRef[] = []
  let reminderFor: string | undefined
  let reminderInputID: string | undefined
  for (const input of inputs) {
    if (input.type !== "synthetic") continue
    const meta = input.metadata
    if (meta?.source === "opencode-async-inbox" && meta.replyID === input.id && typeof meta.threadID === "string")
      replies.push({ threadID: meta.threadID, replyID: input.id })
    if (meta?.source === source && typeof meta.turnID === "string") {
      reminderFor = meta.turnID
      reminderInputID = input.id
    }
  }
  // Ignore unrelated background notifications, including subagent reports.
  if (!replies.length && !reminderFor && !inputs.some(m => m.type === "user")) return
  const human = inputs.find(m => m.type === "user")
  const stopped = !!human && /^(?:please\s+)?(?:stop\b|cancel\b|abort\b|do not continue\b|don't continue\b|стоп(?=\s|[.!?,]|$)|остановись|прекрати|не продолжай)/iu.test(human.text.trim())
  let nativeQuestion = false
  let repeatsNativeQuestion = false
  for (const message of messages.slice(start + 1, end)) {
    if (message.type !== "assistant") continue
    for (const part of message.content) {
      if (part.type !== "tool" || part.name !== "question" || part.state.status !== "completed") continue
      nativeQuestion = true
      const { questions } = part.state.input
      if (Array.isArray(questions) && questions.some(question =>
        typeof question?.question === "string" && question.question.trim() === finalText)) {
        repeatsNativeQuestion = true
      }
    }
  }
  return { id: last.id, sessionID: session.id, since: inputs.at(-1)!.time.created, finalText,
    replies, reminderFor, reminderInputID, nativeQuestion, repeatsNativeQuestion, stopped }
}

/** Withhold suspect payloads instead of forwarding their surrounding context.
 * No user text, tool outputs, reasoning, paths or reply content are appended. */
export function classifierText(text: string): string | undefined {
  if (text.length > 8000 || /-----BEGIN [\w ]*PRIVATE KEY|(?:password|api[_ -]?key|token|secret)\s*[:=]\s*\S|(?:sk-|gh[pousr]_|AKIA)[\w-]{12,}|Bearer\s+\S+/i.test(text)) return
  return text.replace(/```[\s\S]*?(?:```|$)/g, "[code omitted]")
    .replace(/\bhttps?:\/\/[^\s)]+/g, "[link]")
    .replace(/\b[\w.+-]+@[\w.-]+\.[a-z]{2,}\b/gi, "[email]")
    .replace(/(?:\/Users\/|\/home\/|[A-Z]:\\Users\\)[^\s]+/gi, "[path]")
}
