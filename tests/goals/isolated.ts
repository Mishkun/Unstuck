import assert from "node:assert/strict"
import {resolve} from "node:path"
import {connect} from "../../src/inbox/client"
import {until,withFormsService} from "../forms/isolated"

// Real /goal commands; the service, session, model and inbox are disposable.
await withFormsService(async({root,client,endpoint})=>{
  const inbox=await connect(root,endpoint)
  await inbox.list()
  const session=await client.session.create({location:{directory:root},title:"Disposable goal owner"})
  await client.session.command({sessionID:session.id,name:"goal",text:"Verify a disposable pause"})
  await client.session.command({sessionID:session.id,name:"goal",text:"pause"})
  const rows=await until(async()=>{
    const paused=(await inbox.list()).filter(row=>row.sessionID===session.id && row.body.startsWith("Native goal paused:"))
    return paused.length ? paused : undefined
  })
  assert.equal(rows.length,1)
  assert.equal(rows[0]!.priority,"info")
  assert.match(rows[0]!.body,/Verify a disposable pause/)
  const done=await client.session.create({location:{directory:root},title:"Disposable completion owner",model:{providerID:"local",id:"fake-model"}})
  await client.session.command({sessionID:done.id,name:"goal",text:"Report verification done"})
  await client.session.prompt({sessionID:done.id,text:"Report verification done."})
  const complete=await until(async()=>{
    const matches=(await inbox.list()).filter(row=>row.sessionID===done.id && row.body.startsWith("Native goal complete:"))
    return matches.length ? matches : undefined
  })
  assert.equal(complete.length,1)
  assert.equal(complete[0]!.priority,"info")
  console.log("Real native pause and reviewer-completed goals each published one FYI under the correct session.")
},resolve(import.meta.dir,"../.."),JSON.stringify({verdict:"done",reason:"The disposable verification finished."}))
