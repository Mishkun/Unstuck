import { createHash } from "node:crypto"
import { realpath } from "node:fs/promises"
import { isAbsolute } from "node:path"
import { z } from "zod"
import { runInboxEffect, type Inbox } from "../inbox/application"
import type { Publish } from "../inbox/model"
import { nativeProjectFiles } from "./native"
import { inspectSettlementProject } from "./source"
import { projectPath, projectWorkStore, workStatus, type SettlementOutcome } from "./work"

const prose = z.string().trim().min(1).max(4000)
export const settlementAsk = z.strictObject({
  path: projectPath.refine(path => path.startsWith("projects/") && !/[`\r\n]/.test(path)).max(1024)
    .describe("Exact pj path under projects/"),
  requestID: z.string().trim().min(1).max(256).describe("Stable ID for identical retries"),
  work: z.string().trim().min(1).max(320).refine(work => !/[\r\n]/.test(work)).describe("Name of the work the owner will recognize"),
  doneWhen: prose.describe("What must be true for the work to be done"),
  recommend: z.enum(["done", "not_yet", "dropped"]).describe("Which choice to recommend. Use not_yet if any done criterion is unmet."),
  recommendation: z.string().trim().min(1).max(1982).describe("Why you recommend this choice. The tool adds the choice label."),
  checked: prose.describe("Evidence you verified"),
  notChecked: prose.describe("What remains unverified, or 'Nothing'"),
})
export const settlementApply = z.strictObject({
  messageID: z.string().regex(/^im_[a-f0-9]{64}$/),
})
type SettlementInput = ({ action: "ask" } & z.infer<typeof settlementAsk>) |
  ({ action: "apply" } & z.infer<typeof settlementApply>)
type AppliedSettlement = { status: "awaiting_owner" | "no_choice" } |
  { status: "processed"; outcome: SettlementOutcome; replayed: boolean }

export const nativeSettlementTools = "Native Projects requires the Agent Home native plugin: use project_settle and project_apply_decision with native forms."

const choices: { label: string; consequence: string; outcome: SettlementOutcome }[] = [
  { label: "Yes, it is done", consequence: "The work moves to Done.", outcome: "done" },
  { label: "Not yet", consequence: "Say what is missing in the note. The work stays active.", outcome: "not_yet" },
  { label: "Drop it", consequence: "The work moves to Dropped. You can bring it back in Projects.", outcome: "dropped" },
]

export async function projectSettlement(
  inbox: Inbox, root: string, sessionID: string, owner: string, input: SettlementInput,
  inspect = inspectSettlementProject, stateDirectory?: string,
) {
  // The native plugin owns both the form binding and the work transition.
  // Even an already admitted legacy Inbox answer must not write a second ledger.
  if (nativeProjectFiles()) throw Error(nativeSettlementTools)
  if (!isAbsolute(root)) throw Error("Project workspace must have an absolute path")
  const canonical = await realpath(root)
  if (input.action === "ask") {
    const { path, requestID, work, doneWhen, checked, notChecked, recommend, recommendation } = input
    const label = choices.find(choice => choice.outcome === recommend)!.label
    const publication: Publish = {
      requestID, priority: "async", body: `${work} — is it done?`,
      card: {
        kind: "decision", recommendation: `${label} — ${recommendation}`,
        brief: `The agreed result for ${work}: ${doneWhen}\n\n- Checked: ${checked}\n- Not checked: ${notChecked}`,
        choices: choices.map(({ label, consequence }) => ({ label, consequence })),
      },
    }
    const content = createHash("sha256").update(JSON.stringify(publication)).digest("hex")
    const target = await inspect(canonical, path, sessionID)
    if (canonical !== target.canonical) throw Error("Project workspace changed")
    return runInboxEffect(inbox.publishEffect(sessionID, publication, undefined, async messageID => {
      projectWorkStore(canonical, stateDirectory).update(path, saved => {
        target.assertCurrent()
        const previous = saved.settlementRequests?.[messageID]
        if (previous) {
          if (previous.content !== content) throw Error("Settlement request ID already used for different content")
          if (saved.latestSettlement !== messageID || previous.target !== target.version)
            throw Error("Settlement request is stale; use a fresh request ID")
        }
        const expected = workStatus(saved, target.status)
        if (expected !== "active" && expected !== "parked") throw Error("Project work is already closed")
        if (previous && previous.expected !== expected) throw Error("Work state changed; request a fresh decision")
        if (previous) return
        return { ...saved, latestSettlement: messageID, settlementRequests: {
          ...saved.settlementRequests, [messageID]: { target: target.version, content, expected },
        } }
      })
      return { root: canonical, path, target: target.version }
    }))
  }

  const { messageID } = input
  const record = await inbox.store.get(messageID)
  const binding = record?.projectSettlement
  if (!binding || record.sessionID !== sessionID) throw Error("Unknown project decision for this session")
  if (binding.root !== canonical) throw Error("Project decision belongs to another workspace")
  const target = await inspect(canonical, binding.path, sessionID)
  if (canonical !== target.canonical) throw Error("Project workspace changed")
  return inbox.mutate<AppliedSettlement>(messageID, current => {
    if (current.revision !== 1 || current.disposition === "expired") throw Error("Project decision was withdrawn")
    const reply = current.replies?.findLast(item => item.kind === "answer")
    if (current.disposition !== "answered" || !reply || reply.status !== "admitted")
      return { result: { status: "awaiting_owner" } as const }
    if (reply.author !== owner || reply.revision !== current.revision || reply.wording !== current.body)
      throw Error("No matching admitted owner answer")
    const outcome = choices.find(option => option.label === reply.choice)?.outcome
    if (!outcome) return { result: { status: "no_choice" } as const }

    let replayed = false
    projectWorkStore(canonical, stateDirectory).update(binding.path, saved => {
      const request = saved.settlementRequests?.[messageID]
      if (request?.target !== binding.target) throw Error("Project decision has no matching work request")
      if (request.outcome) {
        if (request.outcome !== outcome) throw Error("Project decision already processed with a different answer")
        replayed = true
        return
      }
      target.assertCurrent()
      if (binding.target !== target.version || saved.latestSettlement !== messageID ||
          request.expected !== workStatus(saved, target.status))
        throw Error("Project decision is stale; request a fresh answer")
      // The result and work transition share a durable transaction; losing
      // the tool response cannot cause another transition after a reopen.
      return {
        ...saved,
        ...(outcome !== "not_yet" ? { state: outcome, until: undefined, sessions: undefined, reopened: undefined } : {}),
        latestSettlement: undefined,
        settlementRequests: { ...saved.settlementRequests, [messageID]: { ...request, outcome } },
      }
    })
    return { result: { status: "processed", outcome, replayed } as const }
  })
}
