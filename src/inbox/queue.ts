import type { Message } from "./model"

export function isThreadUpdate(message: Pick<Message, "priority" | "threadID" | "card"> & {queueIndependent?: boolean}) {
  return !!message.threadID && message.priority === "info" && !message.queueIndependent &&
    (!message.card || message.card.kind === "fyi")
}

/** Passive FYIs share one queue head per explicit thread. Other cards and
 * priorities remain independently actionable. Federated callers must supply
 * qualified thread IDs; never group on session, title or project attribution.
 * Pass unarchived revisions. Select the head before applying snooze, read or
 * disposition filters. No records are mutated. */
export function queueHeads<T extends Message & { queueIndependent?: boolean }>(messages: Iterable<T>): T[] {
  const rows: T[] = []
  const heads = new Map<string, T>()
  for (const message of messages) {
    if (!isThreadUpdate(message)) {
      rows.push(message)
      continue
    }
    const prior = heads.get(message.threadID)
    if (!prior || message.createdAt > prior.createdAt ||
        (message.createdAt === prior.createdAt && message.messageID < prior.messageID))
      heads.set(message.threadID, message)
  }
  return [...rows, ...heads.values()]
}
