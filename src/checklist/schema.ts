import { z } from "zod"

const id = z.string().min(1).regex(/\S/u)
export const checklistState = z.enum(["open", "done", "unable"])
export const checklistTarget = z.strictObject({ messageID: id })
export const checklistSend = checklistTarget.extend({
  requestID: id, text: z.string().optional(), expect: z.enum(["progress", "final"]), revision: z.number().int().positive(),
})
export type ChecklistSend = Omit<z.infer<typeof checklistSend>, "messageID">
export const checklistStepUpdate = checklistTarget.extend({
  stepID: id, state: checklistState.optional(), note: z.string().max(2000).optional(),
}).refine(value => value.state !== undefined || value.note !== undefined, "Supply a state or note")
export const checklistView = z.object({
  revision: z.number().int().positive().optional(),
  lastProgressFingerprint: z.string().optional(),
  steps: z.array(z.object({ id, label: z.string(), state: checklistState, note: z.string().optional() })),
})
export type ChecklistView = z.infer<typeof checklistView>
export type StepEdit = Pick<z.infer<typeof checklistStepUpdate>, "state" | "note">

export class ChecklistChanged extends Error {
  constructor() { super("checklist_changed") }
}

export function isChecklistChanged(error: unknown) {
  return error instanceof ChecklistChanged ||
    (typeof error === "object" && error !== null && "type" in error && error.type === "checklist_changed")
}
