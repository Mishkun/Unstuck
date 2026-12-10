import { expect,spyOn,test } from "bun:test"
import { Inbox } from "../../src/inbox/application"
import { InboxRpc } from "../../src/plugin/rpc"
import { Replies } from "../../src/replies/service"
import { checklistFixture, demoChecklist } from "./checklist-fixture"
const signal = AbortSignal.timeout(60000)
const progressSend = {expect:"progress",revision:1} as const
const finalSend = {expect:"final",revision:1,requestID:"final"} as const

test("history pages preserve agent step edits after restart and exclude other updates", async () => {
  const {id,inbox,replies} = await checklistFixture()
  await replies.setChecklistStep(id,"draft",{state:"done",note:"private note"})
  await inbox.update("ses_owner",id,{card:{...demoChecklist.card,brief:"New instructions"}})
  expect((await inbox.history(id)).items).toHaveLength(1)

  const at = Date.now()
  const clock = spyOn(Date,"now").mockReturnValue(at)
  const changed = {...demoChecklist.card,steps:[{id:"draft",label:"Renamed step"},{id:"added",label:"New work"}]}
  try {
    await inbox.update("ses_owner",id,{expectedRevision:2,card:changed})
    await expect(inbox.update("ses_owner",id,{expectedRevision:2,card:demoChecklist.card})).rejects.toThrow("Revision mismatch")
    await inbox.update("ses_owner",id,{card:{...changed,steps:[...changed.steps].reverse()}})
    await inbox.update("ses_owner",id,{body:"Later wording"})
  } finally { clock.mockRestore() }

  const restarted = new Inbox(inbox.store,inbox.attribution)
  const historyPage = InboxRpc.methods.history.output
  const first = historyPage.parse(await restarted.history(id,1))
  const second = historyPage.parse(await restarted.history(id,1,first.next))
  const third = historyPage.parse(await restarted.history(id,1,second.next))
  expect(first.items[0]).toMatchObject({body:"Later wording",revision:5})
  expect(first.items[0]?.activity).toBeUndefined()
  const changes = [
    {kind:"renamed",index:1,from:demoChecklist.card.steps[0]!.label,to:"Renamed step"},
    {kind:"removed",index:2,label:demoChecklist.card.steps[1]!.label},
    {kind:"added",index:2,label:"New work"},
  ] as const
  const saved = (await inbox.store.get(id))!
  expect(saved.checklistStepEdits?.[0]?.changes).toEqual(changes)
  expect(second.items[0]?.activity).toEqual({type:"checklist_steps_updated",at,revision:3,changes})
  expect(third.items[0]?.activity).toEqual({type:"checklist_steps_updated",at,revision:4,changes:[]})
  expect(third.next).toBeUndefined()
  expect(JSON.stringify(await restarted.history(id))).not.toContain("private note")
  expect(JSON.stringify(await restarted.list())).not.toContain("checklistStepEdits")

  // Records written before positional ordering still render the removal first.
  saved.checklistStepEdits![0]!.changes = [changes[0],changes[2],changes[1]]
  await inbox.store.set(saved)
  expect((await restarted.history(id,1,first.next)).items[0]?.activity).toEqual(second.items[0]?.activity)
})

test("progress and questions survive restart/retry without completing the checklist; later progress and final are independent",async () => {
  const {id,inbox,replies,deliveries} = await checklistFixture()
  await replies.setChecklistStep(id,"draft",{state:"done",note:"Restored successfully"})
  const progress = {kind:"followup" as const,text:"Draft restored. Which second window should I use?",requestID:"progress-1"}
  await replies.save(id,"human",progress)
  const pending = await replies.submit(id,"human",progress,AbortSignal.abort())
  expect(pending.status).toBe("pending")
  expect(await replies.draft(id,"human")).toBeNull()
  expect((await inbox.store.get(id))?.disposition).toBe("open")
  expect((await replies.getChecklist(id)).steps.map(s=>s.state)).toEqual(["done","open"])

  // A new service instance recovers the durable envelope, not a rebuilt summary.
  await replies.setChecklistStep(id,"draft",{note:"Later private correction"})
  const restarted = new Replies(inbox,replies.admit)
  await restarted.recover(signal)
  const retries = await Promise.all([
    restarted.submit(id,"human",progress,signal),
    restarted.submit(id,"human",progress,signal),
  ])
  expect(retries.map(reply=>reply.id)).toEqual([pending.id,pending.id])
  expect(deliveries.size).toBe(1)
  expect(deliveries.get(pending.id)?.text).toContain(progress.text)
  expect(deliveries.get(pending.id)?.text).not.toContain("Later private correction")
  await restarted.save(id,"human",progress)
  expect(await restarted.draft(id,"human")).toBeNull()
  await expect(restarted.submit(id,"human",{...progress,text:"Changed retry"},signal)).rejects.toThrow("different content")

  const later = await restarted.submit(id,"human",{
    kind:"followup",text:"I found the second window and am checking focus.",requestID:"progress-2",
  },signal)
  expect(later.id).not.toBe(pending.id)
  expect((await inbox.store.get(id))?.disposition).toBe("open")
  await expect(restarted.sendChecklist(id,"human",finalSend,signal)).rejects.toThrow("checklist_changed")
  await restarted.setChecklistStep(id,"focus",{state:"unable",note:"Focus is blocked"})
  // All steps settled still requires a deliberate finish.
  expect((await inbox.store.get(id))?.disposition).toBe("open")
  const final = await restarted.sendChecklist(id,"human",finalSend,AbortSignal.abort())
  expect(final.status).toBe("pending")
  expect(final.text).toContain("Later private correction")
  expect(final.text).toContain("Unable: Check keyboard focus")
  expect((await inbox.store.get(id))?.disposition).toBe("answered")
  const afterFinalRestart = new Replies(inbox,replies.admit)
  await afterFinalRestart.recover(signal)
  expect((await afterFinalRestart.sendChecklist(id,"human",finalSend,signal)).id).toBe(final.id)
  expect(deliveries.size).toBe(3)
  const history = (await inbox.history(id)).items.filter(row=>row.activity?.type==="reply")
  expect(history.map(row=>row.activity?.type==="reply" && row.activity.reply.kind).sort()).toEqual(["answer","followup","followup"])
})

test("atomic progress snapshot accepts zero marked steps, deduplicates original snapshot and permits later snapshots",async () => {
  const {id,inbox,replies,deliveries} = await checklistFixture()
  const question = {...progressSend,requestID:"snapshot-1",text:"Which window should I use?"}
  await replies.save(id,"human",{requestID:question.requestID,text:question.text,kind:"followup"})
  const first = await replies.sendChecklist(id,"human",question,AbortSignal.abort())
  expect(first.kind).toBe("followup")
  expect(first.text).toContain("Checklist progress (not finished)")
  expect(first.text.match(/- Open:/g)).toHaveLength(2)
  expect(first.text).toContain(question.text)
  expect(await replies.draft(id,"human")).toBeNull()
  expect((await inbox.store.get(id))?.disposition).toBe("open")
  await replies.setChecklistStep(id,"draft",{state:"done",note:"Restored"})
  const restarted = new Replies(inbox,replies.admit)
  const duplicate = await restarted.sendChecklist(id,"human",question,signal)
  expect(duplicate).toEqual({...first,status:"admitted",deliveredAt:expect.any(Number)})
  expect(duplicate.text).not.toContain("Restored")
  await expect(restarted.sendChecklist(id,"human",{...question,text:"Different"},signal)).rejects.toThrow("different content")
  await expect(restarted.submit(id,"human",{requestID:question.requestID,text:question.text,kind:"followup"},signal)).rejects.toThrow("different content")
  const later = await restarted.sendChecklist(id,"human",{...progressSend,requestID:"snapshot-2"},signal)
  expect(later.text).toContain("Done: Restore a saved reply after closing the pane. — Restored")
  expect(later.text).toContain("Open: Check keyboard focus")
  expect((await inbox.store.get(id))?.disposition).toBe("open")
  await restarted.setChecklistStep(id,"focus",{state:"done"})
  const final = await restarted.sendChecklist(id,"human",finalSend,signal)
  expect(final.kind).toBe("answer")
  expect((await restarted.sendChecklist(id,"human",question,signal)).id).toBe(first.id)
  await expect(restarted.sendChecklist(id,"human",{...progressSend,requestID:"snapshot-3"},signal)).rejects.toThrow("checklist_changed")
  expect(deliveries.size).toBe(3)
})

test("sends reject non-checklists, expired cards and reserved request IDs",async () => {
  const {id,inbox,replies} = await checklistFixture()
  await expect(replies.sendChecklist(id,"human",{...progressSend,requestID:`checklist:${id}`},signal)).rejects.toThrow("Reserved")
  await expect(replies.sendChecklist(id,"human",{...finalSend,requestID:`checklist:${id}`},signal)).rejects.toThrow("Reserved")
  const {messageID} = await inbox.publish("ses_owner",{requestID:"question",priority:"async",body:"A question"})
  await expect(replies.sendChecklist(messageID,"human",{...progressSend,requestID:"invalid"},signal)).rejects.toThrow("not a checklist")
  await inbox.update("ses_owner",id,{disposition:"expired"})
  await expect(replies.sendChecklist(id,"human",{...progressSend,revision:2,requestID:"expired"},signal)).rejects.toThrow("checklist_changed")
})

test("progress snapshots latest persisted card wording and saved notes, not an earlier UI revision",async () => {
  const {id,inbox,replies} = await checklistFixture()
  await replies.setChecklistStep(id,"draft",{state:"done",note:"Verified"})
  await inbox.update("ses_owner",id,{body:"Updated request",card:{...demoChecklist.card,steps:[
    {id:"draft",label:"Updated step label"},{id:"added",label:"New work"},
  ]}})
  const sent = await replies.sendChecklist(id,"human",{...progressSend,revision:2,requestID:"updated-card"},signal)
  expect(sent.revision).toBe(2)
  expect(sent.wording).toBe("Updated request")
  expect(sent.text).toContain("Done: Updated step label — Verified")
  expect(sent.text).toContain("Open: New work")
  expect(sent.text).not.toContain("Check keyboard focus")
  expect((await inbox.store.get(id))?.disposition).toBe("open")
})

test("partial/private progress survives reopen; revise by exact step identity, including removal and reuse",async () => {
  const {id,inbox,replies,deliveries} = await checklistFixture()
  await replies.setChecklistStep(id,"draft",{state:"done",note:"private first pass"})
  await replies.setChecklistStep(id,"draft",{state:"open"})
  await replies.setChecklistStep(id,"draft",{state:"done"})
  expect(JSON.stringify(await inbox.history(id))).not.toContain("private first pass")
  expect(JSON.stringify(await inbox.list())).not.toContain("private first pass")
  expect((await new Replies(inbox,replies.admit).getChecklist(id)).steps[0].note).toBe("private first pass")
  await expect(replies.sendChecklist(id,"human",finalSend,signal)).rejects.toThrow("checklist_changed")
  expect(deliveries.size).toBe(0)
  await replies.setChecklistStep(id,"focus",{state:"unable",note:"No second window"})
  await inbox.update("ses_owner",id,{card:{...demoChecklist.card,steps:[{id:"draft",label:"Verify the restored draft."}]}})
  await expect(replies.setChecklistStep(id,"focus",{note:"stale edit"})).rejects.toThrow("removed")
  await inbox.update("ses_owner",id,{card:{...demoChecklist.card,steps:[
    {id:"focus",label:"Refocus the original pane."},{id:"draft",label:"Verify the restored draft."}]}})
  expect((await replies.getChecklist(id)).steps).toEqual([
    {id:"focus",label:"Refocus the original pane.",state:"open",note:undefined},
    {id:"draft",label:"Verify the restored draft.",state:"done",note:"private first pass"},
  ])
})

test("finish snapshots steps and settlement together; edit/delete cannot mutate the sent summary; uncertain delivery recovers once",async () => {
  const {id,inbox,replies,deliveries} = await checklistFixture()
  await replies.setChecklistStep(id,"draft",{state:"done"})
  await replies.setChecklistStep(id,"focus",{state:"unable",note:"No second window"})
  await expect(replies.submit(id,"human",{requestID:"generic",kind:"answer",text:"Finished"},signal)).rejects.toThrow("Use Send on the checklist")
  const first = replies.sendChecklist(id,"human",finalSend,AbortSignal.abort())
  const edit = replies.setChecklistStep(id,"focus",{note:"Changed after finish"})
  const reply = await first
  await expect(edit).rejects.toThrow("no longer open")
  expect(reply.status).toBe("pending")
  const stored = await inbox.store.get(id)
  expect(stored?.disposition).toBe("answered")
  expect(stored?.replies?.[0].delivery.sessionID).toBe("ses_owner")
  expect(stored?.replies?.[0].delivery.text).toContain("Unable: Check keyboard focus from a second Mac window. — No second window")
  expect(deliveries.size).toBe(0)
  await replies.recover(signal)
  const again = await replies.sendChecklist(id,"human",finalSend,signal)
  expect(again).toEqual({...reply,status:"admitted",deliveredAt:expect.any(Number)})
  expect(deliveries.size).toBe(1)
  expect((await inbox.history(id)).items.filter(row=>row.activity?.type==="reply")).toHaveLength(1)
})

test("a concurrent card edit introducing an open step prevents premature settlement",async () => {
  const {id,inbox,replies,deliveries} = await checklistFixture()
  await Promise.all(demoChecklist.card.steps.map(step=>replies.setChecklistStep(id,step.id,{state:"done"})))
  const update = inbox.update("ses_owner",id,{card:{...demoChecklist.card,steps:[
    ...demoChecklist.card.steps,{id:"history",label:"Verify the thread history."},
  ]}})
  const finish = replies.sendChecklist(id,"human",finalSend,signal)
  await update
  await expect(finish).rejects.toThrow("checklist_changed")
  expect(deliveries.size).toBe(0)
  expect((await inbox.store.get(id))?.disposition).toBe("open")
  await replies.setChecklistStep(id,"history",{state:"done"})
  const input = {...finalSend,revision:2}
  const results = await Promise.all([replies.sendChecklist(id,"human",input,signal),replies.sendChecklist(id,"human",input,signal)])
  expect(results[0].id).toBe(results[1].id)
  expect(deliveries.size).toBe(1)
  expect(results[0].revision).toBe(2)
})
