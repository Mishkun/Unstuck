import { createHash } from "node:crypto"
import type { MessageRecord } from "../inbox/model"
import type { ChecklistSend, ChecklistView, StepEdit } from "./schema"

export function checklistProgress(record: MessageRecord): ChecklistView {
  if (record.card?.kind !== "checklist") throw Error("Message is not a checklist")
  const saved = new Map(record.checklistProgress?.map(step => [step.id, step]))
  return { steps: record.card.steps.map(({id, label}) => {
    const progress = saved.get(id)
    return { id, label, state: progress?.state ?? "open", ...(progress?.note ? {note:progress.note} : {}) }
  }) }
}

export function editProgress(record: MessageRecord, stepID: string, patch: StepEdit) {
  const result = checklistProgress(record)
  if (record.disposition !== "open") throw Error("Checklist is no longer open")
  const step = result.steps.find(s => s.id === stepID)
  if (!step) throw Error("This step was removed")
  if (patch.state !== undefined) step.state = patch.state
  if (patch.note !== undefined) {
    const note = patch.note.trim()
    if (note) step.note = note
    else delete step.note
  }
  return { result, next: { ...record, checklistProgress: result.steps.map(({label, ...saved}) => saved) } }
}

export function checklistFingerprint(steps: ChecklistView["steps"]) {
  // Compare the step data the recipient sees, independent of host-local IDs.
  return createHash("sha256").update(JSON.stringify(steps.map(step => [step.label, step.state, step.note?.trim() ?? ""]))).digest("hex")
}

export function checklistSummary(steps: ChecklistView["steps"], expect: ChecklistSend["expect"], text = "") {
  const heading = expect === "final" ? "Checklist finished:" : "Checklist progress (not finished):"
  const state = {done:"Done", unable:"Unable", open:"Open"}
  return heading + "\n" + steps.map(step =>
    `- ${state[step.state]}: ${step.label}${step.note ? ` — ${step.note}` : ""}`,
  ).join("\n") + (text.trim() ? `\n\n${text}` : "")
}
