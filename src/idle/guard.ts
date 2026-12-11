import { createHash } from "node:crypto"
import { classifierText, type ReplyRef, type Turn } from "./turn"

/** `reminder-pending`, `reminded` and `missing` belong to records written by the
 * retired corrective-prompt flow; they are terminal for this version. */
export type RecordState = "checking" | "unavailable" | "skipped" | "awaiting-result" | "publish-pending" | "published" |
  "resolved" | "reminder-pending" | "reminded" | "missing"
export type Handoff = {
  sessionID: string; turnID: string; state: RecordState; reason?: string
  reminderID: string; kind?: "ask" | "result" | "final"; replies: ReplyRef[]; since: number
  evidence?: string
}
export interface GuardPorts {
  current(): Promise<Turn | undefined>
  read(turnID: string): Promise<Handoff | undefined>
  write(item: Handoff): Promise<void>
  classify(finalText: string): Promise<"ask" | "result" | "none">
  evidence(turn: Turn, item: Handoff): Promise<{ coveredAsk: boolean; missing: ReplyRef[] }>
  /** Publish the final message itself; idempotent per turn and thread. */
  publish(item: Handoff, replies: ReplyRef[], observed: Turn): Promise<void>
}

/** Caller serializes each SID. Save intent before publication; retries reuse
 * the deterministic request ID, so the inbox keeps one item per turn/thread. */
export async function inspect(p: GuardPorts, allFinals = false) {
  const turn = await p.current()
  if (!turn || turn.stopped || turn.reminderFor) return
  let item = await p.read(turn.id)
  if (item && !["checking", "unavailable", "publish-pending"].includes(item.state)) return
  item ??= {
    sessionID: turn.sessionID, turnID: turn.id, state: "checking", since: turn.since, replies: turn.replies,
    reminderID: "msg_" + createHash("sha256").update(`${turn.sessionID}/${turn.id}`).digest("hex").slice(0, 26),
  }
  const save = async (state: RecordState, reason?: string) => {
    item.state = state
    if (reason) item.reason = reason
    else delete item.reason
    await p.write(item)
  }
  const stillCurrent = async () => {
    const observed = await p.current()
    return observed?.id === turn.id && !observed.stopped
  }
  try {
    // Keep an unfinished final's policy when recovering its publication.
    if (allFinals || item.kind === "final") {
      if (turn.repeatsNativeQuestion || !turn.finalText.trim()) { await save("skipped"); return }
      if (classifierText(turn.finalText) === undefined) { await save("unavailable", "assistant text withheld by privacy filter"); return }
      item.kind = "final"
    }
    await p.write(item)
    if (!item.kind) {
      let evidence = await p.evidence(turn, item)
      const safe = classifierText(turn.finalText)
      if (safe === undefined) { await save("unavailable", "assistant text withheld by privacy filter"); return }
      if (turn.replies.length && !evidence.missing.length) { await save("resolved"); return }
      if (!turn.replies.length && evidence.coveredAsk) { await save("skipped"); return }
      const label = await p.classify(safe)
      if (label === "result" && evidence.missing.length) item.kind = "result"
      else if (label === "ask" && !evidence.coveredAsk) item.kind = "ask"
      else {
        if (evidence.missing.length && await stillCurrent()) {
          evidence = await p.evidence(turn, item)
          if (!evidence.missing.length) { await save("resolved"); return }
          item.evidence = "reply delivered; no same-thread publication observed"
          await save("awaiting-result")
          return
        }
        await save("skipped")
        return
      }
    }
    const evidence = await p.evidence(turn, item)
    if (!await stillCurrent()) { await save("skipped", "a newer turn superseded this one"); return }
    if (item.replies.length ? !evidence.missing.length : evidence.coveredAsk) { await save("resolved"); return }
    await save("publish-pending")
    if (!await stillCurrent()) { await save("skipped", "session changed before publication"); return }
    await p.publish(item, evidence.missing, turn)
    await save("published")
  } catch (error) {
    // Keep diagnostics allowlisted: SDK/model exceptions may echo the prompt.
    await save("unavailable", error instanceof GuardFailure ? error.message : "handoff check or write unavailable")
  }
}

export class GuardFailure extends Error {}
