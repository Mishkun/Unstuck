import { expect, test } from "bun:test"
import { createBridge } from "./bridge"
import { aggregateInbox, identity } from "../../src/federation/aggregate"
import type { Connection } from "../../src/inbox/client"
import { checklistFixture, demoChecklist } from "../../tests/cards/checklist-fixture"
import { InboxRpc } from "../../src/plugin/rpc"
import { Replies } from "../../src/replies/service"
import type { ChecklistSend, StepEdit } from "../../src/checklist/schema"

test("checking one step validates its revision on the owner without listing either inbox",async()=>{
  const f=await checklistFixture()
  let lists=0, unrelated=0, legacy=false, offline=false
  const inbox=aggregateInbox([{
    id:"local",label:"local",discover:async()=>({
      list:async()=>{lists++;return (await f.inbox.list()).items},
      getChecklist:async(id:string)=>{
        if(offline) throw Error("offline")
        const view=await f.replies.getChecklist(id)
        return legacy ? {steps:view.steps} : view
      },
      setChecklistStep:(id:string,step:string,patch:StepEdit)=>f.replies.setChecklistStep(id,step,patch),
      watch:()=>()=>{},
    }) as unknown as Connection,
  },{id:"remote",label:"remote",discover:async()=>{unrelated++;throw Error("offline")}}])
  const bridge=createBridge({inbox})
  try {
    const params={messageID:identity("local","message",f.id),stepID:identity("local","step",JSON.stringify([f.id,"draft"])),patch:{state:"done"},expectedRevision:1}
    expect(await bridge.handle({id:"edit",method:"checklist.set",params})).toMatchObject({ok:true})
    expect(await bridge.handle({id:"stale",method:"checklist.set",params:{...params,expectedRevision:2,patch:{state:"open"}}}))
      .toMatchObject({ok:false,error:{code:"revision_mismatch",outcome:"not_started"}})
    expect((await f.replies.getChecklist(f.id)).steps[0]?.state).toBe("done")
    expect(lists).toBe(0)
    legacy=true
    expect(await bridge.handle({id:"older-host",method:"checklist.set",params})).toMatchObject({ok:true})
    expect(lists).toBe(1)
    offline=true
    expect(await bridge.handle({id:"offline",method:"checklist.set",params:{...params,patch:{state:"unable"}}}))
      .toMatchObject({ok:false,error:{outcome:"not_started"}})
    expect((await f.replies.getChecklist(f.id)).steps[0]?.state).toBe("done")
    expect(unrelated).toBe(0)
  }finally{await bridge.close()}
})

test("old remote host fails closed without falling back to ordinary reply or final", async () => {
  const calls: string[] = []
  const inbox = aggregateInbox([{
    id:"remote",label:"remote",remote:true,
    discover:async()=>({
      reply:async()=>{calls.push("reply")},
      finishChecklist:async()=>{calls.push("finish")},
      watch:()=>()=>{},
    }) as unknown as Connection,
  }])
  const bridge = createBridge({inbox})
  try {
    const response = await bridge.handle({id:"unsupported",method:"checklist.send",
      params:{messageID:identity("remote","message","m"),requestID:"progress-1",expect:"progress",revision:1}})
    expect(response.ok).toBe(false)
    expect(calls).toEqual([])
  } finally {await bridge.close()}
})

test("native history carries step edits for the owning host", async () => {
  const local = await checklistFixture(), remote = await checklistFixture()
  const historyPage = InboxRpc.methods.history.output
  const inbox = aggregateInbox([local,remote].map((fixture,index) => ({
    id:index ? "remote" : "local", label:index ? "remote" : "local", remote:!!index,
    discover:async()=>({
      history:async(threadID:string)=>(historyPage.parse(await fixture.inbox.history(threadID))).items,
      watch:()=>()=>{},
    }) as unknown as Connection,
  })))
  const bridge = createBridge({inbox})
  try {
    const steps = demoChecklist.card.steps.map(step => step.id === "focus" ? {...step,label:"Check focus on both Macs"} : step)
    await remote.inbox.update("ses_owner",remote.id,{card:{...demoChecklist.card,steps}})
    const localThread = identity("local","thread",local.id)
    const remoteThread = identity("remote","thread",remote.id)
    const read = (threadID:string) => bridge.handle({id:threadID,method:"history",params:{threadID}})
    const [own,other] = await Promise.all([read(remoteThread),read(localThread)])
    expect(own).toMatchObject({ok:true,result:[{threadID:remoteThread},{
      threadID:remoteThread, messageID:identity("remote","message",remote.id),
      activity:{type:"checklist_steps_updated",at:expect.any(Number),revision:2,changes:[
        {kind:"renamed",index:2,from:demoChecklist.card.steps[1]!.label,to:"Check focus on both Macs"},
      ]},
    }]})
    expect(other).toMatchObject({ok:true,result:[{threadID:localThread}]})
  } finally { await bridge.close() }
})

test("native progress routes to the owning host and survives bridge/service recreation before final completion", async () => {
  const local = await checklistFixture(), remote = await checklistFixture()
  let replies = remote.replies
  let signal = AbortSignal.abort()
  function bridge() {
    const inbox = aggregateInbox([local, remote].map((fixture, index) => ({
      id: index ? "remote" : "local", label: index ? "remote" : "local", remote: !!index,
      discover: async () => ({
        list: async () => (await fixture.inbox.list()).items,
        history: async (id: string) => (await fixture.inbox.history(id)).items,
        getChecklist: (id: string) => fixture.replies.getChecklist(id),
        setChecklistStep: (id: string, stepID: string, patch: StepEdit) => fixture.replies.setChecklistStep(id, stepID, patch),
        sendChecklist: (id: string, input: ChecklistSend) => (index ? replies : fixture.replies).sendChecklist(id, "human", input, signal),
        watch: () => () => {},
      }) as unknown as Connection,
    })))
    return createBridge({inbox})
  }
  let client = bridge(), sequence = 0
  const messageID = identity("remote","message",remote.id)
  async function request(method: string, params: object) {
    const response = await client.handle({id:String(++sequence),method,params})
    expect(response.ok).toBe(true)
    if (!response.ok) throw Error(response.error.message)
    return response.result as any
  }
  try {
    const params = {messageID,requestID:"native-progress-1",text:"Where should I check focus?",expect:"progress",revision:1}
    const unexpected = await client.handle({id:"invalid",method:"checklist.send",params:{...params,expectedRevision:2}})
    expect(unexpected).toMatchObject({ok:false,error:{code:"invalid_params",outcome:"not_started"}})
    const stale = await client.handle({id:"stale",method:"checklist.send",params:{...params,revision:2}})
    expect(stale).toMatchObject({ok:false,error:{code:"checklist_changed",outcome:"not_started"}})
    const premature = await client.handle({id:"premature",method:"checklist.send",params:{...params,expect:"final"}})
    expect(premature).toMatchObject({ok:false,error:{code:"checklist_changed",outcome:"not_started"}})
    expect(remote.deliveries.size).toBe(0)
    const first = await request("checklist.send",params)
    expect(first.status).toBe("pending")
    expect(first.text.match(/- Open:/g)).toHaveLength(2)
    expect((await remote.inbox.store.get(remote.id))?.disposition).toBe("open")
    expect((await local.inbox.store.get(local.id))?.replies).toBeUndefined()
    await client.close()
    replies = new Replies(remote.inbox,remote.replies.admit)
    signal = new AbortController().signal
    client = bridge()
    const checklist = await request("checklist.get",{messageID})
    const {steps} = checklist
    expect(checklist.lastProgressFingerprint).toMatch(/^[a-f0-9]{64}$/)
    await request("checklist.set",{messageID,stepID:steps[0].id,patch:{state:"done",note:"Saved after first send"}})
    const retry = await request("checklist.send",params)
    expect(retry.id).toBe(first.id)
    expect(retry.text).toBe(first.text)
    expect(retry.status).toBe("admitted")
    const later = await request("checklist.send",{messageID,requestID:"native-progress-2",expect:"progress",revision:1})
    expect(later.text).toContain("Saved after first send")
    expect(later.id).not.toBe(first.id)
    expect((await remote.inbox.store.get(remote.id))?.disposition).toBe("open")
    await request("checklist.set",{messageID,stepID:steps[1].id,patch:{state:"unable",note:"No second window"}})
    const finalParams = {...params,requestID:"native-final",expect:"final",text:"Please check the second Mac on Thursday."}
    const final = await request("checklist.send",finalParams)
    expect(final.kind).toBe("answer")
    expect(final.text).toEndWith(finalParams.text)
    expect((await request("checklist.send",finalParams)).id).toBe(final.id)
    expect((await request("checklist.send",params)).text).toBe(first.text)
    expect((await remote.inbox.store.get(remote.id))?.disposition).toBe("answered")
    expect(remote.deliveries.size).toBe(3)
    expect(local.deliveries.size).toBe(0)
  } finally { await client.close() }
})
