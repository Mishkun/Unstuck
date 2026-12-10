// Isolated real RPC + local fake provider; no production sessions or network.
import assert from "node:assert/strict"
import { mkdtemp, mkdir, writeFile, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { Service } from "@opencode/client/service"
import { InboxRpc } from "../../src/plugin/rpc"
import { connect } from "../../src/inbox/client"
import { demoChecklist } from "./checklist-fixture"

const root = await mkdtemp(join(tmpdir(), "checklist-progress-"))
const file = join(root, "state/opencode/service.json")
const fake = Bun.serve({hostname:"127.0.0.1",port:0,async fetch(request) {
  const {model} = await request.json()
  const chunks = [
    {index:0,delta:{role:"assistant",content:"Progress received."},finish_reason:null},
    {index:0,delta:{},finish_reason:"stop"},
  ].map(c=>`data: ${JSON.stringify({id:"local",model,created:1,object:"chat.completion.chunk",choices:[c]})}\n\n`)
  return new Response(chunks.join("")+"data: [DONE]\n\n",{headers:{"content-type":"text/event-stream"}})
}})
try {
  const env = {
    HOME:root,TMPDIR:root,XDG_CONFIG_HOME:join(root,"config"),XDG_CACHE_HOME:join(root,"cache"),
    XDG_STATE_HOME:join(root,"state"),XDG_DATA_HOME:join(root,"data"),XDG_RUNTIME_DIR:join(root,"runtime"),
    OPENCODE_DISABLE_UPDATE:"1",INBOX_PROJECT_ROOT:root,
    OPENCODE_CONFIG_CONTENT:JSON.stringify({plugins:[resolve(import.meta.dir,"../..")],enabled_providers:["local"],
      model:"local/fake",small_model:"local/fake",autoupdate:false,share:"disabled",provider:{local:{npm:"@ai-sdk/openai-compatible",
        options:{apiKey:"fixture",baseURL:`http://127.0.0.1:${fake.port}/v1`},models:{fake:{name:"Fixture"}}}}}),
  }
  await mkdir(join(env.XDG_CACHE_HOME,"opencode"),{recursive:true})
  await writeFile(join(env.XDG_CACHE_HOME,"opencode/models.json"),"{}")
  const profile = `(version 1)(allow default)(deny network-outbound)(allow network-outbound (remote ip "localhost:${fake.port}"))`
  const command = ["sandbox-exec","-p",profile,Bun.which("opencode")!,"serve","--service","--hostname","127.0.0.1","--port","0"]
  const version = Bun.spawnSync(["opencode","--version"]).stdout.toString().trim().replace(/^opencode v/,"")
  let endpoint = await Service.ensure({file,version,env,command})
  let conn = await connect(root,endpoint)
  try { await conn.list() }
  catch (error) {
    console.error("Private service plugin diagnostics:", JSON.stringify(await conn.client.plugin.list({location:{directory:root}})))
    throw error
  }
  const session = await conn.client.session.create({location:{directory:root},title:"Checklist progress fixture",model:{providerID:"local",id:"fake"}})
  const wait = () => conn.client.experimental.session.wait({sessionID:session.id},{signal:AbortSignal.timeout(15000)})
  const {messageID} = await conn.client.rpc(InboxRpc).publish({...demoChecklist,sessionID:session.id},{location:{directory:root}})
  const input = {requestID:"progress-1",text:"Which window should I use?",expect:"progress",revision:1} as const
  await conn.saveDraft(messageID,{requestID:input.requestID,text:input.text,kind:"followup"})
  await assert.rejects(conn.sendChecklist(messageID,{...input,expect:"final"}),{
    type:"checklist_changed",message:"checklist_changed",
  })
  const first = await conn.sendChecklist(messageID,input)
  assert.equal(first.status,"admitted")
  assert.equal(first.kind,"followup")
  assert.equal(first.text.match(/- Open:/g)?.length,2)
  assert.equal(await conn.getDraft(messageID),null)
  assert.equal((await conn.list()).find(r=>r.messageID===messageID)?.disposition,"open")
  await wait()
  await conn.setChecklistStep(messageID,"draft",{state:"done",note:"Verified after first snapshot"})
  await Service.stop({file,pty:"clear"})
  endpoint = await Service.ensure({file,version,env,command})
  conn = await connect(root,endpoint)
  await conn.list()
  const retry = await conn.sendChecklist(messageID,input)
  assert.equal(retry.id,first.id)
  assert.equal(retry.text,first.text)
  await assert.rejects(conn.sendChecklist(messageID,{...input,text:"Changed retry"}))
  const second = await conn.sendChecklist(messageID,{requestID:"progress-2",expect:"progress",revision:1})
  assert(second.text.includes("Verified after first snapshot"))
  assert(second.text.includes("Open: Check keyboard focus"))
  await wait()
  assert.equal((await conn.list()).find(r=>r.messageID===messageID)?.disposition,"open")
  await conn.setChecklistStep(messageID,"focus",{state:"unable",note:"No second window"})
  const finalInput = {requestID:"final",text:"Please check the second window.",expect:"final",revision:1} as const
  const final = await conn.sendChecklist(messageID,finalInput)
  assert.equal(final.kind,"answer")
  assert(final.text.endsWith(finalInput.text))
  assert.equal((await conn.sendChecklist(messageID,finalInput)).id,final.id)
  await wait()
  assert.equal((await conn.history(messageID)).filter(r=>r.activity?.type==="reply").length,3)
  assert.equal((await conn.list({disposition:"all"})).find(r=>r.messageID===messageID)?.disposition,"answered")
  console.log("PASS: real RPC zero-step question, atomic progress, service restart, retry identity, later progress and deliberate duplicate-safe final.")
} finally {
  if (await Bun.file(file).exists()) await Service.stop({file,pty:"clear"})
  await fake.stop(true)
  await rm(root,{recursive:true,force:true})
}
