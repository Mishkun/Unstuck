// Real Plannotator + disposable OpenCode service. Never opens a browser or writes to the live Inbox.
import assert from "node:assert/strict"
import { mkdir, writeFile } from "node:fs/promises"
import { join, resolve } from "node:path"
import { InboxRpc } from "../../src/plugin/rpc"
import { connect } from "../../src/inbox/client"
import { until, withFormsService } from "../forms/isolated"

await withFormsService(async ({root, endpoint, client}) => {
  const c = await connect(root, endpoint)
  await c.list()
  const owner = await client.session.create({location:{directory:root}, title:"Disposable review owner"})
  const options = {location:{directory:root}}
  const rpc = client.rpc(InboxRpc)
  const home = join(root,"home"), input = join(root,"review.md")
  const data = join(home,".plannotator")
  await mkdir(data,{recursive:true})
  await writeFile(input,"# Example\n\nReview this paragraph.")
  const log = Bun.file(join(root,"review.stderr"))
  const review = Bun.spawn([Bun.which("plannotator")!, "annotate", input], {
    cwd:root, env:{...process.env, HOME:home, PLANNOTATOR_DATA_DIR:data, PLANNOTATOR_BROWSER:"none"},
    stdin:"pipe", stdout:"ignore", stderr:log,
  })
  try {
    const url = await until(async () => (await log.text()).match(/Plannotator session ready: (http:\/\/(?:localhost|127\.0\.0\.1):\d+)/)?.[1])
    const ask = await rpc.publish({sessionID:owner.id, requestID:"review", priority:"ack", body:"Review the example", card:{kind:"review", brief:"Please review", url}}, options)
    await rpc.publish({sessionID:owner.id, threadID:ask.threadID, requestID:"question", priority:"blocking", body:"Independent question"}, options)
    await rpc.publish({sessionID:owner.id, threadID:ask.threadID, requestID:"web", priority:"ack", body:"External link",
      card:{kind:"review", brief:"Independent review", url:"https://example.org/review"}}, options)
    assert.equal((await c.list()).length,3)
    const started = Date.now()
    const close = await fetch(new URL("/api/exit", url), {method:"POST", signal:AbortSignal.timeout(3000)})
    assert(close.ok, `Plannotator exit returned ${close.status}`)
    await Promise.race([review.exited,Bun.sleep(6000).then(()=>{throw Error("Plannotator did not exit")})])
    const deadline = Date.now() + 23000
    let rows = await c.list()
    while (rows.length === 3 && Date.now() < deadline) { await Bun.sleep(200); rows = await c.list() }
    assert.equal(rows.length,2)
    assert(rows.every(r=>r.messageID!==ask.messageID))
    const history = await c.history(ask.threadID)
    assert.equal(history.find(r => r.messageID === ask.messageID)?.disposition, "expired")
    assert.equal(history.length,3)
    console.log(`Plannotator closed → request expired in ${((Date.now()-started)/1000).toFixed(1)} s. Question and unrelated review stayed open; all three retained in history.`)
  } finally { review.kill(); await review.exited }
}, process.env.REVIEW_INBOX_CHECKOUT ?? resolve(import.meta.dir,"../.."), undefined, {inspectLocalProcesses:true})
