import { publicationID, type MessageRecord } from "../inbox/model"

const requestPrefix = "idle-handoff:"

export function handoffRequestID(turnID: string, threadID?: string) {
  return `${requestPrefix}${turnID}:${threadID ?? "ask"}`
}

/** Captured final messages use their own prefix: an info capture in a reply
 * thread must never match the retired notice filter below. */
export function captureRequestID(turnID: string, threadID?: string, standalone: "ask" | "final" = "ask") {
  return `idle-capture:${turnID}:${threadID ?? standalone}`
}

// Use the original publication identity, which survives edits, expiry and
// removal of the complementary reconciliation pointer. Matching copy alone
// cannot distinguish a real owner's update from the retired automatic notice.
export function isLegacyReplyNotice(record: MessageRecord) {
  const { publication: p, threadID, sessionID, messageID } = record
  if (p.priority !== "info" || p.threadID !== threadID || threadID === messageID ||
      !p.requestID.startsWith(requestPrefix)) return false
  const [, turnID] = p.requestID.split(":")
  return !!turnID?.startsWith("msg_") && p.requestID === handoffRequestID(turnID, threadID) &&
    messageID === publicationID(sessionID, p.requestID)
}
