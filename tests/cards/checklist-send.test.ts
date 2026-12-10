import { expect,test } from "bun:test"
import { Replies } from "../../src/replies/service"
import { checklistFixture, demoChecklist } from "./checklist-fixture"

const signal = new AbortController().signal

test("one Send reports progress while open, then atomically closes with the final message and retries once", async () => {
  const {id,inbox,replies,deliveries} = await checklistFixture()
  await replies.setChecklistStep(id,"draft",{state:"done"})
  const progress = await replies.sendChecklist(id,"human",{
    expect:"progress",revision:1,requestID:"progress",text:"Which window should I use?",
  },signal)
  expect(progress.kind).toBe("followup")
  expect(progress.text).toStartWith("Checklist progress (not finished):\n")
  expect(progress.text).toEndWith("\n\nWhich window should I use?")
  expect((await inbox.store.get(id))?.disposition).toBe("open")

  await replies.setChecklistStep(id,"focus",{state:"unable",note:"No second window"})
  const input = {expect:"final",revision:1,requestID:"final",text:"Please check the focus on another Mac."} as const
  const result = await replies.sendChecklist(id,"human",input,AbortSignal.abort())
  expect(result.kind).toBe("answer")
  expect(result.text).toStartWith("Checklist finished:\n")
  expect(result.text).toContain("Unable: Check keyboard focus from a second Mac window. — No second window")
  expect(result.text).toEndWith("\n\nPlease check the focus on another Mac.")
  const settled = await inbox.store.get(id)
  expect(settled?.disposition).toBe("answered")
  expect(settled?.replies?.at(-1)?.id).toBe(result.id)
  expect(deliveries.size).toBe(1)

  let finalAdmissions = 0
  const restarted = new Replies(inbox, async delivery => {
    finalAdmissions++
    return replies.admit(delivery,signal)
  })
  const retries = await Promise.all([
    restarted.sendChecklist(id,"human",input,signal),
    restarted.sendChecklist(id,"human",input,signal),
  ])
  expect(retries.map(reply=>reply.id)).toEqual([result.id,result.id])
  expect(finalAdmissions).toBe(1)
  expect(deliveries.size).toBe(2)
  for (const change of [{text:"Different text"},{expect:"progress" as const},{revision:2}]) {
    await expect(restarted.sendChecklist(id,"human",{...input,...change},signal)).rejects.toThrow("different content")
  }
})

test("stale revision or intent sends nothing, saves no reply and leaves the checklist open", async () => {
  const {id,inbox,replies,deliveries} = await checklistFixture()
  const input = {expect:"final",revision:1,requestID:"not-sent"} as const
  await expect(replies.sendChecklist(id,"human",input,signal)).rejects.toThrow("checklist_changed")
  await Promise.all(demoChecklist.card.steps.map(step=>replies.setChecklistStep(id,step.id,{state:"done"})))
  await expect(replies.sendChecklist(id,"human",{...input,expect:"progress"},signal)).rejects.toThrow("checklist_changed")
  await inbox.update("ses_owner",id,{body:"Updated wording"})
  await expect(replies.sendChecklist(id,"human",input,signal)).rejects.toThrow("checklist_changed")
  expect(deliveries.size).toBe(0)
  const unchanged = await inbox.store.get(id)
  expect(unchanged?.disposition).toBe("open")
  expect(unchanged?.replies).toBeUndefined()
})

test("retrying a pending legacy progress send delivers its saved snapshot", async () => {
  const {id,inbox,replies,deliveries} = await checklistFixture()
  await replies.setChecklistStep(id,"draft",{state:"done"})
  const input = {expect:"progress",revision:1,requestID:"legacy-progress",text:"Which window?"} as const
  const saved = await replies.sendChecklist(id,"human",input,AbortSignal.abort())
  await inbox.mutate(id,r => {
    const updated = r.replies!.map(({checklistSend: _, ...reply}) => ({
      ...reply,
      delivery: {...reply.delivery, metadata:{...reply.delivery.metadata, checklistProgressText:input.text}},
    }))
    return {next:{...r,replies:updated},result:undefined}
  })
  await replies.setChecklistStep(id,"focus",{state:"done"})

  const retried = await replies.sendChecklist(id,"human",input,signal)
  expect(retried.id).toBe(saved.id)
  expect(retried.text).toBe(saved.text)
  expect(deliveries.size).toBe(1)
  await expect(replies.sendChecklist(id,"human",{...input,text:"Different text"},signal))
    .rejects.toThrow("different content")
})

test("a checklist result uses ordinary delivery even if the row retains provider-stop metadata", async () => {
  const {id,inbox,replies,deliveries} = await checklistFixture()
  // Updating an open provider-stop decision to a checklist retains its internal metadata.
  await inbox.mutate(id,r => ({
    next:{...r,providerStop:{idleID:"old-idle",idleAt:1,choices:[]}},result:undefined,
  }))
  await Promise.all(demoChecklist.card.steps.map(step=>replies.setChecklistStep(id,step.id,{state:"done"})))
  const sent = await replies.sendChecklist(id,"human",{expect:"final",revision:1,requestID:"final"},signal)

  expect(deliveries.get(sent.id)).toMatchObject({endpoint:"synthetic"})
  expect(deliveries.get(sent.id)?.providerStop).toBeUndefined()
})
