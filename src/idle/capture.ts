import type { Card, Priority } from "../inbox/model"

const titleLimit = 120
const briefLimit = 16000

/** Plain text of the message's first sentence, for the queue title.
 * Leading blank lines, headings, rules and code fences are skipped. */
export function captureTitle(text: string): string {
  const lines = text.split(/\r?\n/)
  let paragraph = ""
  let fenced = false
  for (const raw of lines) {
    const line = raw.trim()
    if (/^(```|~~~)/.test(line)) { fenced = !fenced; if (paragraph) break; continue }
    if (fenced) continue
    if (!line || /^#{1,6}(\s|$)/.test(line) || /^([-*_]\s*){3,}$/.test(line) || /^\|/.test(line)) {
      if (paragraph) break
      continue
    }
    paragraph += (paragraph ? " " : "") + line
  }
  const plain = stripMarkdown(paragraph)
  const sentence = firstSentence(plain)
  return cap(sentence || "Message from the session", titleLimit)
}

function stripMarkdown(text: string) {
  return text
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/<((?:https?|mailto):[^>]+)>/g, "$1")
    .replace(/`+([^`]*)`+/g, "$1")
    .replace(/(\*\*|__)(.+?)\1/g, "$2")
    .replace(/(^|[\s(])[*_]([^*_\s][^*_]*?)[*_](?=[\s).,!?:;]|$)/g, "$1$2")
    .replace(/~~(.+?)~~/g, "$1")
    .replace(/^(\s*(?:>\s*)+)/, "")
    .replace(/^\s*(?:[-*+]|\d+[.)])\s+(?:\[[ xX]\]\s+)?/, "")
    .replace(/\s+/g, " ")
    .trim()
}

function firstSentence(text: string) {
  const match = /^.+?[.!?…。！？](?=\s|$)/u.exec(text)
  return (match ? match[0] : text).trim()
}

function cap(text: string, limit: number) {
  if (text.length <= limit) return text
  const cut = text.slice(0, limit - 1)
  const space = cut.lastIndexOf(" ")
  return (space > limit * 0.6 ? cut.slice(0, space) : cut).replace(/[\s,;:.–—-]+$/u, "") + "…"
}

/** One self-contained Inbox item for a captured final message. The title is
 * the body; the card carries the full message and the capture marker. */
export function capturePublication(finalText: string, kind: "ask" | "result") {
  const text = finalText.trim()
  const brief = text.length > briefLimit ? text.slice(0, briefLimit - 1) + "…" : text
  const priority: Priority = kind === "ask" ? "async" : "info"
  const card: Card = kind === "ask"
    ? { kind: "question", brief, origin: "capture" }
    : { kind: "fyi", brief, origin: "capture" }
  return { priority, body: captureTitle(text), card }
}
