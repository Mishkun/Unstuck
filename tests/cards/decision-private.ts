// Isolated macOS/OpenCode fixture. Generated tool calls, no real provider or account.
import assert from "node:assert/strict"
import { mkdtemp, mkdir, writeFile, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { Service } from "@opencode/client/service"
import { InboxRpc } from "../../src/plugin/rpc"
import { connect } from "../../src/inbox/client"
import { decision, publication } from "./decision-fixture"
import { demoChecklist } from "./checklist-fixture"

const root = await mkdtemp(join(tmpdir(), "decision-card-"))
const file = join(root, "state/opencode/service.json")
let threadID = "", calls = 0
const fake = Bun.serve({ hostname: "127.0.0.1", port: 0, async fetch(request) {
  const { model, messages, tools } = await request.json()
  assert.equal(model, "fake")
  const human = messages.findLastIndex((m: { role: string }) => m.role === "user")
  const after = messages.slice(human + 1)
  const tool = tools?.find((t: {function:{name:string}}) => t.function.name === "inbox_publish")
  const publish = tool && human >= 0 && !after.some((m: {role:string}) => m.role === "tool")
  const args = !threadID ? publication : { requestID:"quiet-result", threadID, priority:"info",
    body:"Quiet sessions now stay visible.", card:{kind:"fyi", brief:"Reopened the inbox and verified the thread stays visible until a result arrives."} }
  if (publish) { calls++; assert(tool.function.parameters.properties.card) }
  const delta = publish ? { role:"assistant", tool_calls:[{index:0,id:`call_${calls}`,type:"function",
    function:{name:"inbox_publish",arguments:JSON.stringify(args)}}] } : { role:"assistant", content:"Posted." }
  const chunks = [
    {index:0,delta,finish_reason:null}, {index:0,delta:{},finish_reason:publish ? "tool_calls" : "stop"},
  ].map(c => `data: ${JSON.stringify({id:"local",model,created:1,object:"chat.completion.chunk",choices:[c]})}\n\n`)
  return new Response(chunks.join("")+"data: [DONE]\n\n",{headers:{"content-type":"text/event-stream"}})
} })
try {
  const env = {
    HOME:root,TMPDIR:root,XDG_CONFIG_HOME:join(root,"config"),XDG_CACHE_HOME:join(root,"cache"),
    XDG_STATE_HOME:join(root,"state"),XDG_DATA_HOME:join(root,"data"),XDG_RUNTIME_DIR:join(root,"runtime"),
    OPENCODE_DISABLE_UPDATE:"1",INBOX_PROJECT_ROOT:root,
    OPENCODE_CONFIG_CONTENT:JSON.stringify({ plugins:[resolve(import.meta.dir,"../..")], enabled_providers:["local"],
      model:"local/fake",small_model:"local/fake",autoupdate:false,share:"disabled",provider:{local:{npm:"@ai-sdk/openai-compatible",
        options:{apiKey:"fixture",baseURL:`http://127.0.0.1:${fake.port}/v1`},models:{fake:{name:"Fixture"}}}} }),
  }
  await mkdir(join(env.XDG_CACHE_HOME,"opencode"),{recursive:true})
  await writeFile(join(env.XDG_CACHE_HOME,"opencode/models.json"),"{}")
  const profile = `(version 1)(allow default)(deny network-outbound)(allow network-outbound (remote ip "localhost:${fake.port}"))`
  const version = Bun.spawnSync(["opencode","--version"]).stdout.toString().trim().replace(/^opencode v/,"")
  const endpoint = await Service.ensure({ file, version, env, command:["sandbox-exec","-p",profile,Bun.which("opencode")!,"serve","--service","--hostname","127.0.0.1","--port","0"] })
  const conn = await connect(root,endpoint)
  await conn.list()
  const s = await conn.client.session.create({location:{directory:root},title:"Decision fixture",model:{providerID:"local",id:"fake"}})
  const wait = () => conn.client.experimental.session.wait({sessionID:s.id},{signal:AbortSignal.timeout(15000)})
  await conn.client.session.prompt({sessionID:s.id,text:"Publish the quiet-session policy decision."})
  await wait()
  const [ask] = await conn.list()
  assert.equal(calls,1)
  assert.deepEqual(ask?.card,decision)
  threadID = ask!.threadID
  const draft = {kind:"answer" as const,requestID:"human-choice",choice:decision.choices[0]!.label,text:"Keep delivered requests separate from new actions."}
  await conn.saveDraft(ask!.messageID,draft)
  assert.deepEqual(await conn.getDraft(ask!.messageID),draft)
  const reply = await conn.reply(ask!.messageID,draft)
  assert.equal(reply.status,"admitted")
  assert.equal(reply.choice,draft.choice)
  assert.equal(reply.text,draft.text)
  assert.equal((await conn.reply(ask!.messageID,draft)).id,reply.id)
  await wait()
  const reopened = await connect(root,endpoint)
  const history = await reopened.history(threadID)
  assert.equal(calls,2)
  assert.deepEqual(history.map(r => r.activity?.type ?? r.card?.kind),["decision","reply","fyi"])
  assert.equal(history[2]?.sessionID,s.id)
  assert.equal(await reopened.getDraft(ask!.messageID),null)
  const alternative = { ...publication, card:{...decision,recommendation:"Different publication."}, sessionID:s.id }
  await assert.rejects(reopened.client.rpc(InboxRpc).publish(alternative,{location:{directory:root}}))
  const {messageID} = await reopened.client.rpc(InboxRpc).publish({...demoChecklist,sessionID:s.id},{location:{directory:root}})
  assert.equal((await reopened.getChecklist(messageID)).steps[0]?.state,"open")
  await reopened.setChecklistStep(messageID,"draft",{state:"done",note:"Verified"})
  await reopened.setChecklistStep(messageID,"draft",{note:""})
  const progress = await reopened.setChecklistStep(messageID,"focus",{state:"unable"})
  assert(!("note" in progress.steps[0]!))
  const {revision} = await reopened.getChecklist(messageID)
  assert(revision !== undefined)
  const final = {requestID:"final",expect:"final",revision} as const
  const finished = await reopened.sendChecklist(messageID,final)
  assert.equal((await reopened.sendChecklist(messageID,final)).id,finished.id)
  console.log("PASS: one real tool call publishes the decision, one admitted answer, agent publishes a same-thread FYI, reopened client reads all three.")
} finally {
  if (await Bun.file(file).exists()) await Service.stop({file,pty:"clear"})
  await fake.stop(true)
  await rm(root,{recursive:true,force:true})
}
