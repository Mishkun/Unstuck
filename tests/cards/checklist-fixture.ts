import { Inbox } from "../../src/inbox/application"
import type { Delivery, MessageRecord, Publish } from "../../src/inbox/model"
import { Replies } from "../../src/replies/service"

export const demoChecklist = {
  priority: "async", requestID: "rollout-checklist-v1", body: "Can you verify the inbox before rollout?",
  card: {kind:"checklist", brief:"Test the inbox in a disposable Rex pane. Mark a step **unable** if it needs another device.",
    steps: [{id:"draft",label:"Restore a saved reply after closing the pane."},
      {id:"focus",label:"Check keyboard focus from a second Mac window."}]},
} satisfies Publish

export async function checklistFixture() {
  const records = new Map<string,MessageRecord>()
  const inbox = new Inbox({
    async get(id) { return structuredClone(records.get(id)) },
    async set(record) { records.set(record.messageID,structuredClone(record)) },
    async *all() { for (const record of records.values()) yield structuredClone(record) },
  },async () => ({title:"Rollout verification",projectStatus:"ok",sessionStatus:"known",projects:[{name:"Release",path:"projects/release"}]}))
  const deliveries = new Map<string,Delivery>()
  const replies = new Replies(inbox,async delivery => { deliveries.set(delivery.id,delivery); return "admitted" })
  const {messageID:id} = await inbox.publish("ses_owner",demoChecklist)
  return {inbox,replies,deliveries,id}
}
