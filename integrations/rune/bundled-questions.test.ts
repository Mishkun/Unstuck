import { expect, test } from "bun:test"
import { createBridge } from "./bridge"
import { aggregateInbox, identity } from "../../src/federation/aggregate"
import { Inbox } from "../../src/inbox/application"
import type { Delivery, MessageRecord, Publish } from "../../src/inbox/model"
import { agentPublishInput, InboxRpc } from "../../src/plugin/rpc"
import { Replies } from "../../src/replies/service"
import type { Connection } from "../../src/inbox/client"
import { bundleView, type BundleSend } from "../../src/forms/bundle"

const publication = {
  requestID: "invite", body: "How should I handle the invitation?", priority: "async",
  card: { kind: "decision", brief: "Please reply by Friday.", questions: [
    { key: "attend", title: "Will you attend?", options: [{value:"yes",label:"Accept (Recommended)"},{value:"no",label:"Decline"}] },
    { key: "topic", title: "What topic should I suggest?" },
    { key: "notes", title: "Anything else?", required: false },
  ] },
} satisfies Publish
const signal = new AbortController().signal
const attend = {key:"attend",value:"yes"}
const topic = {key:"topic",value:"  Пример\nwith a second line  ",custom:true} as const
type Send = Omit<BundleSend, "messageID">
const submission = (requestID: string, ...answers: Send["answers"]): Send => ({revision:1,requestID,answers})

async function fixture() {
  // Serialize through the storage boundary so recreating a service exercises the saved wire shape.
  const records = new Map<string,string>()
  const inbox = new Inbox({
    async get(id) { const data = records.get(id); return data ? JSON.parse(data) : undefined },
    async set(record) { records.set(record.messageID, JSON.stringify(record)) },
    async *all() { for (const data of records.values()) yield JSON.parse(data) as MessageRecord },
  }, async () => ({title:"Fixture",projects:[],projectStatus:"ok",sessionStatus:"known"}))
  const deliveries: Delivery[] = []
  let admission: "pending" | "admitted" | "undeliverable" = "admitted"
  const service = () => new Replies(inbox, async delivery => { deliveries.push(delivery); return admission })
  const {messageID:id} = await inbox.publish("ses_fixture", agentPublishInput.parse(publication))
  return {inbox,id,deliveries,service,admission: (status: typeof admission) => { admission = status }}
}

test("publishes through the ordinary async decision schema without accepting an ambiguous or blocking bundle", async () => {
  const f = await fixture()
  expect((await f.inbox.list()).items).toMatchObject([{card:publication.card,priority:"async",disposition:"open"}])
  await expect(f.inbox.publish("ses_fixture",{...publication,requestID:"block",priority:"blocking"})).rejects.toThrow("requires priority async")
  expect(agentPublishInput.safeParse({...publication,card:{...publication.card,
    questions:[publication.card.questions[0],publication.card.questions[0]]}}).success).toBe(false)
  expect(agentPublishInput.safeParse({...publication,card:{...publication.card,recommendation:"Yes"}}).success).toBe(false)
  expect(f.deliveries).toHaveLength(0)
})

test("partial answers preserve card state and cross-host routing across bridge and service recreation", async () => {
  const local = await fixture(), remote = await fixture()
  expect(local.id).toBe(remote.id)
  const calls: string[] = []
  function makeBridge() {
    return createBridge({inbox:aggregateInbox(([["local",local],["remote",remote]] as const).map(([host,fixture]) => ({
      id:host,label:host,remote:host === "remote",
      discover:async () => {
        calls.push(host)
        const replies = fixture.service()
        return {
          watch:()=>()=>{},
          getQuestions:(id:string)=>replies.getQuestions(id),
          sendQuestions:(id:string,input:Send)=>replies.sendQuestions(id,"human",input,signal),
        } as unknown as Connection
      },
    })))})
  }
  let bridge = makeBridge(), sequence = 0
  const messageID = identity("remote","message",remote.id)
  const request = (method: string, params: object) => bridge.handle({id:String(++sequence),method,params:{messageID,...params}})
  try {
    const invalid = await request("questions.send",submission("invalid",{key:"attend",value:"bad"}))
    expect(invalid).toMatchObject({ok:false,error:{code:"question_bundle_rejected",outcome:"not_started"}})
    const stale = await request("questions.send",{...submission("stale",attend),revision:2})
    expect(stale).toMatchObject({ok:false,error:{code:"question_bundle_rejected",outcome:"not_started"}})
    const first = await request("questions.send",submission("first",attend))
    expect(first).toMatchObject({ok:true,result:{kind:"followup",status:"admitted"}})
    expect(await remote.service().getQuestions(remote.id)).toMatchObject({disposition:"open"})
    await bridge.close()
    bridge = makeBridge()
    expect(await request("questions.get",{})).toMatchObject({ok:true,result:{disposition:"open",answers:[{...attend,status:"admitted"}]}})
    const replay = await request("questions.send",submission("first",attend))
    if (!first.ok || !replay.ok) throw Error("Missing reply receipt")
    expect(replay.result).toEqual(first.result)
    const firstReceipt = await request("questions.get",{})
    if (!firstReceipt.ok) throw Error("Missing first answer receipt")
    const firstAnswer = bundleView.parse(firstReceipt.result).answers[0]
    expect(firstAnswer).toMatchObject({...attend,status:"admitted",deliveredAt:expect.any(Number)})
    const duplicate = await request("questions.send",submission("duplicate",attend))
    expect(duplicate).toMatchObject({ok:false,error:{code:"question_bundle_rejected",outcome:"not_started"}})
    const final = await request("questions.send",submission("second",topic))
    expect(final).toMatchObject({ok:true,result:{kind:"answer",status:"admitted"}})
    expect(await request("questions.get",{})).toMatchObject({ok:true,result:{disposition:"answered",answers:[
      {...attend,status:"admitted",deliveredAt:expect.any(Number)},{...topic,status:"admitted",deliveredAt:expect.any(Number)},
    ]}})
    const confirmed = await remote.service().getQuestions(remote.id)
    expect(confirmed.answers[0]).toEqual(firstAnswer)
    expect(remote.deliveries).toHaveLength(2)
    for (const delivery of remote.deliveries)
      expect(delivery).toMatchObject({sessionID:"ses_fixture",endpoint:"synthetic",delivery:"queue",metadata:{messageID:remote.id,threadID:remote.id}})
    const history = InboxRpc.methods.history.output.parse(await remote.inbox.history(remote.id,20,undefined,"ses_fixture"))
    const summaries = [
      {kind:"followup",questionBundle:true,text:"Will you attend?: Accept (Recommended)",deliveredAt:confirmed.answers[0].deliveredAt},
      {kind:"answer",questionBundle:true,text:`What topic should I suggest?: ${topic.value}`,deliveredAt:confirmed.answers[1].deliveredAt},
    ]
    expect(history.items.flatMap(row => row.activity?.type === "reply" ? [row.activity.reply] : [])).toMatchObject(summaries)
    // History and immediate list previews also format replies saved by the old build.
    await remote.inbox.mutate(remote.id, record => ({
      next: {...record,replies:record.replies!.map((reply,index) => ({
        ...reply,text:index === 0 ? "Partial answers\n\nWill you attend?\nAccept (Recommended)" :
          `Question bundle complete\n\nWhat topic should I suggest?\n${topic.value}`,
      }))},
      result:undefined,
    }))
    const legacy = InboxRpc.methods.history.output.parse(await remote.inbox.history(remote.id,20,undefined,"ses_fixture"))
    expect(legacy).toEqual(history)
    const list = InboxRpc.methods.list.output.parse(await remote.inbox.list({disposition:"all"}))
    expect(list.items[0].replyPreview).toMatchObject(summaries)
    expect(remote.deliveries.map(delivery => JSON.parse(delivery.text.split("\n\n").at(-1)!))).toEqual([
      {status:"partial",answers:[{key:"attend",question:"Will you attend?",answer:"Accept (Recommended)",option:"yes"}],remaining:["topic"]},
      {status:"complete",answers:[{key:"topic",question:"What topic should I suggest?",answer:topic.value}],remaining:[]},
    ])
    expect(calls).toEqual(["remote","remote"])
    expect(local.deliveries).toHaveLength(0)
  } finally { await bridge.close() }
})

test("concurrent answers cannot overtake pending delivery; failures restore answers without settling", async () => {
  const f = await fixture()
  const send = (input: Send) => f.service().sendQuestions(f.id,"human",input,signal)
  f.admission("pending")
  const outcomes = await Promise.allSettled([send(submission("first",attend)),send(submission("conflict",attend))])
  expect(outcomes.map(result => result.status)).toEqual(["fulfilled","rejected"])
  await expect(send(submission("early",topic))).rejects.toThrow("still queued")
  await expect(f.inbox.update("ses_fixture",f.id,{card:{...publication.card,questions:[{key:"other",title:"New ask"}]}})).rejects.toThrow("cannot be replaced")
  await expect(f.service().submit(f.id,"human",{kind:"answer",text:"bypass",requestID:"plain"},signal)).rejects.toThrow("question bundle")
  f.admission("undeliverable")
  await f.service().recover(signal)
  expect(await f.service().getQuestions(f.id)).toMatchObject({disposition:"open",answers:[{...attend,status:"undeliverable"}]})
  f.admission("admitted")
  expect(await send(submission("retry",attend))).toMatchObject({kind:"followup",status:"admitted"})
  f.admission("pending")
  const final = await send(submission("final",topic))
  expect(final).toMatchObject({kind:"answer",status:"pending"})
  expect(await f.service().getQuestions(f.id)).toMatchObject({disposition:"open"})
  f.admission("admitted")
  await f.service().recover(signal)
  expect(await f.service().getQuestions(f.id)).toMatchObject({disposition:"answered"})
  expect(await send(submission("final",topic))).toMatchObject({id:final.id,status:"admitted"})
})
