import {test,expect} from "bun:test"
import {createBridge,type Response} from "../../integrations/rune/bridge"
import {aggregateInbox,identity} from "../../src/federation/aggregate"
import {ProjectInputError,ProjectSessionUnconfirmed,projectSource,type ProjectReader} from "../../src/projects/source"
import type {Connection} from "../../src/inbox/client"
test("bridge routes only local project members and classifies unknown delivery",async()=>{
  const inbox=aggregateInbox(["local","ssh:home"].map(id=>({id,label:id,remote:id!=="local",discover:async()=>({}) as never})))
  const calls:any[]=[]
  let mode="ok"
  const bridge=createBridge({inbox,projects:{
    list:async()=>[],detail:async()=>({sessions:[],tasks:[]}),
    create:async input=>{calls.push(input);return {path:`projects/${input.slug}`}},
    followup:async input=>{
      if(mode==="blocked") throw new ProjectInputError("Not a member")
      if(mode==="lost") throw Error("Secret payload")
      calls.push(input);return {status:"admitted",inputID:"msg_one"}
    },
  }})
  const p={path:"projects/a",sessionID:identity("local","session","ses_member"),text:"Go",requestID:"one"}
  const ask=(id:string,method:string,params:unknown)=>bridge.handle({id,method,params})
  expect((await ask("1","projects.followup",p)).ok).toBe(true)
  expect(calls[0].sessionID).toBe("ses_member")
  expect(await ask("2","projects.followup",{...p,sessionID:identity("ssh:home","session","ses_member")})).toMatchObject({ok:false,error:{outcome:"not_started"}})
  expect(calls).toHaveLength(1)
  mode="blocked"
  expect(await ask("3","projects.followup",p)).toMatchObject({ok:false,error:{outcome:"not_started"}})
  mode="lost"
  expect(await ask("4","projects.followup",p)).toMatchObject({ok:false,error:{outcome:"unknown"}})
  expect(await ask("5","projects.create",{slug:"a",title:"A"})).toMatchObject({ok:true,result:{path:"projects/a"}})
  expect(await ask("6","projects.create",{slug:"../escape",title:"A"})).toMatchObject({ok:false,error:{outcome:"not_started"}})
})

test("captain projection qualifies only resolved identities; captain intent pins a local SID",async()=>{
  const inbox=aggregateInbox(["local","ssh:home"].map(id=>({id,label:id,remote:id!=="local",discover:async()=>({}) as never})))
  const project={path:"projects/a",name:"A",status:"backlog",open:0,active:0,closed:0}
  const calls:unknown[]=[]
  const bridge=createBridge({inbox,projects:{
    list:async()=>[project],
    detail:async()=>({tasks:[],sessions:[
      {id:"ses_main",title:"Main",status:"idle",sourceID:"local"},
      {id:"ses_captain",title:"Captain",status:"idle",sourceID:"local"},
    ],mainSessionID:"ses_main",captain:{status:"resolved",sessionID:"ses_captain"}}),
    followup:async input=>{calls.push(input);return {status:"admitted",inputID:"msg_one"}},
  }})
  const ask=(id:string,method:string,params:unknown)=>bridge.handle({id,method,params})
  const sessionID=identity("local","session","ses_captain")
  expect(await ask("1","projects.detail",{path:project.path})).toMatchObject({
    ok:true,result:{mainSessionID:identity("local","session","ses_main"),captain:{status:"resolved",sessionID}},
  })
  const input={path:project.path,text:"Go",requestID:"one",intent:"captain"}
  expect(await ask("2","projects.followup",{...input,sessionID})).toMatchObject({ok:true})
  expect(await ask("3","projects.followup",input)).toMatchObject({ok:false,error:{outcome:"not_started"}})
  expect(await ask("4","projects.followup",{...input,sessionID,intent:"guess"})).toMatchObject({ok:false,error:{outcome:"not_started"}})
  expect(await ask("5","projects.followup",{...input,sessionID:identity("ssh:home","session","ses_captain")})).toMatchObject({ok:false,error:{outcome:"not_started"}})
  expect(calls).toEqual([{...input,sessionID:"ses_captain"}])
})

test("the project source and bridge qualify verified hosts, reject unverified rows, and pin remote captain admission",async()=>{
  const path="projects/example", remoteHost="ssh:home"
  const localID="ses_local", captainID="ses_captain", missingID="ses_missing", invalidID="ses_invalid"
  const sessions=[captainID,localID,missingID,invalidID].map(id=>({id,title:`Saved ${id}`}))
  const record={path,name:"Example",status:"in-progress",mainSessionID:captainID,sessions,
    taskCounts:{open:1,in_progress:0,closed:0},
    tasks:[{id:"task",title:"Example task",status:"open",deps:[],claimed_by_sessions:[localID,captainID,missingID,invalidID]}],
  }
  const localProject={...record,path:"projects/local",mainSessionID:localID,
    sessions:sessions.filter(session=>session.id===localID),tasks:[]}
  const read:ProjectReader=async(cwd,args)=>({version:1,ok:true,data:args[0]==="list"
    ? {projects:[record,localProject]}
    : {project:cwd.endsWith(localProject.path) ? localProject : record}})
  const prompts:{host:string;sessionID:string;id:string}[]=[]
  const opened:string[]=[]
  let captainOnLocal=false, captainOnRemote=true, remoteMembership=true, remoteOffline=true
  let remoteAttribution=0, remoteDiscoveries=0
  const remoteContacted=Promise.withResolvers<void>(), remoteReady=Promise.withResolvers<void>()
  let remoteReadGate:Promise<void>|undefined
  let remoteReadStarted:()=>void=()=>{}
  const remoteLookups:string[]=[]
  const connect=(host:string)=>({
    directory:"/fixture",
    watch:()=>()=>{},
    attribution:async()=>{
      if(host!=="local") remoteAttribution++
      return {projects:remoteMembership?[{path,name:record.name}]:[],sessionStatus:"known",projectStatus:"ok"}
    },
    client:{
      rpc:()=>({projectRoot:async()=>({root:"/fixture"}),get:async()=>null}),
      session:{
        get:async({sessionID}:{sessionID:string})=>{
          if(host===remoteHost) {
            remoteLookups.push(sessionID)
            if(remoteOffline) throw Error("offline")
            if(remoteReadGate) {
              remoteReadStarted()
              await remoteReadGate
            }
          }
          if(host==="local" && sessionID===invalidID) throw {_tag:"SessionNotFoundError",sessionID:"ses_different"}
          const present=sessionID===captainID ? (host==="local"?captainOnLocal:captainOnRemote) : host==="local" && sessionID===localID
          if(!present) throw {_tag:"SessionNotFoundError",sessionID}
          return {id:sessionID,title:`Native ${sessionID}`,agent:sessionID===captainID?"captain-fable":"Manager",
            time:{created:10},location:{directory:"/fixture"}}
        },
        active:async()=>host===remoteHost ? {[captainID]:{type:"running"}} : {},
        prompt:async(input:{sessionID:string;id:string;text:string})=>{
          prompts.push({host,sessionID:input.sessionID,id:input.id})
          return {id:input.id,sessionID:input.sessionID,payload:{text:input.text}}
        },
      },
      form:{list:async()=>({data:[]})},permission:{request:{list:async()=>({data:[]})}},
      experimental:{job:{list:async()=>[]}},
    },
  }) as unknown as Connection
  const local=connect("local"), remote=connect(remoteHost)
  const inbox=aggregateInbox([
    {id:"local",label:"Mac",discover:async()=>local},
    {id:remoteHost,label:"Home",remote:true,discover:async()=>{
      remoteDiscoveries++
      if(remoteOffline) throw Error("offline")
      remoteContacted.resolve()
      await remoteReady.promise
      return remote
    }},
  ])
  const source=()=>projectSource(()=>inbox.get("local"),read,undefined,undefined,{
    retainDetails:true,remoteHosts:[{id:remoteHost,connect:()=>inbox.get(remoteHost)}],
  })
  const bridge=createBridge({inbox,projects:source(),openSession:async id=>{opened.push(id)}})
  let index=0
  const ask=(method:string,params:unknown={},partial?:(response:Response)=>void)=>bridge.handle({id:String(++index),method,params},partial)
  const row=(host:string,id:string)=>identity(host,"session",id)
  const target=row(remoteHost,captainID), localTarget=row("local",localID)
  const missingTarget=row("unknown",missingID), invalidTarget=row("unknown",invalidID)
  const send={path,sessionID:target,text:"Continue",requestID:"once",intent:"captain"}
  try {
    expect(await ask("projects.detail",{path:localProject.path})).toMatchObject({ok:true,result:{
      mainSessionID:localTarget,sessions:[{id:localTarget,status:"idle"}],
    }})
    expect(remoteDiscoveries).toBe(0)
    remoteOffline=false
    expect(await ask("projects.preview")).toMatchObject({ok:true,result:[
      {outline:{mainSessionID:row("unknown",captainID)}},{outline:{mainSessionID:row("unknown",localID)}},
    ]})
    const partial=Promise.withResolvers<Response>()
    const started=performance.now()
    let completed=false
    const final=ask("projects.detail",{path},partial.resolve).finally(()=>{completed=true})
    try {
      expect(await Promise.race([partial.promise,final])).toMatchObject({ok:true,partial:true,result:{
        mainSessionID:row("unknown",captainID),
        sessions:expect.arrayContaining([{id:localTarget,title:`Native ${localID}`,status:"idle"},
          {id:row("unknown",captainID),title:`Saved ${captainID}`,status:"unknown"}]),
        tasks:[{owners:[localTarget,row("unknown",captainID),missingTarget,invalidTarget]}],
      }})
      const localMs=performance.now()-started
      const localFrame=await partial.promise
      expect(localFrame.ok && (localFrame.result as {captain?:unknown}).captain).toBeUndefined()
      await remoteContacted.promise
      expect(completed).toBe(false)
      expect(await ask("session.open",{sessionID:localTarget})).toMatchObject({ok:true})
      expect(await ask("session.open",{sessionID:row("unknown",captainID)})).toMatchObject({
        ok:false,error:{outcome:"not_started"},
      })
      expect(await ask("projects.detail",{path:localProject.path})).toMatchObject({ok:true,result:{
        mainSessionID:localTarget,sessions:[{id:localTarget,status:"idle"}],
      }})
      await Bun.sleep(100)
      expect(completed).toBe(false)
      console.log(`Projects bridge: local verified frame in ${localMs.toFixed(1)} ms; remote still pending at ${(performance.now()-started).toFixed(1)} ms`)
    } finally {remoteReady.resolve()}
    const enriched=await final
    expect(enriched.id).toBe((await partial.promise).id)
    expect(enriched).toMatchObject({ok:true,result:{
      mainSessionID:target,captain:{status:"resolved",sessionID:target},
      sessions:expect.arrayContaining([{id:localTarget,title:`Native ${localID}`,status:"idle"},
        {id:target,title:`Native ${captainID}`,status:"working"},
        {id:missingTarget,title:`Saved ${missingID}`,status:"unknown"},
        {id:invalidTarget,title:`Saved ${invalidID}`,status:"unknown"}]),
      tasks:[{owners:[localTarget,target,missingTarget,invalidTarget]}],
    }})
    console.log(`Projects bridge: enriched reply in ${(performance.now()-started).toFixed(1)} ms after releasing discovery`)
    expect(remoteLookups.toSorted()).toEqual([captainID,missingID].sort())
    expect(await ask("session.open",{sessionID:missingTarget})).toMatchObject({ok:false,error:{outcome:"not_started"}})
    expect(await ask("session.open",{sessionID:target})).toMatchObject({ok:false,error:{outcome:"not_started"}})
    expect(opened).toEqual([localID])
    expect(await ask("projects.followup",{...send,intent:undefined})).toMatchObject({ok:false,error:{outcome:"not_started"}})
    expect(await ask("projects.followup",{...send,sessionID:row("local",captainID)})).toMatchObject({ok:false,error:{outcome:"not_started"}})
    const admitted=await ask("projects.followup",send)
    expect(admitted).toMatchObject({ok:true,result:{status:"admitted"}})
    expect(await ask("projects.followup",send)).toMatchObject({ok:true,result:admitted.ok?admitted.result:null})
    expect(prompts).toEqual([{host:remoteHost,sessionID:captainID,id:expect.stringMatching(/^msg_/)}])
    expect(remoteAttribution).toBeGreaterThan(1)

    const oldRemote=Promise.withResolvers<void>(), oldRemoteStarted=Promise.withResolvers<void>()
    remoteReadGate=oldRemote.promise
    remoteReadStarted=oldRemoteStarted.resolve
    const old=ask("projects.detail",{path},()=>{})
    try {
      await oldRemoteStarted.promise
      // Same path, new generation: don't reuse a pending remote read or its pj snapshot.
      remoteReadGate=undefined
      record.tasks[0]!.title="Refreshed task"
      expect(await ask("projects.detail",{path})).toMatchObject({ok:true,result:{
        tasks:[{title:"Refreshed task"}],captain:{status:"resolved",sessionID:target},
      }})
      expect(await old).toMatchObject({ok:false,error:{outcome:"not_started"}})
    } finally {oldRemote.resolve()}

    remoteMembership=false
    expect(await ask("projects.followup",{...send,requestID:"no-membership"})).toMatchObject({
      ok:false,error:{outcome:"not_started",message:expect.stringContaining("membership in this project")},
    })
    const summary=(await source().preview!())[0]!
    expect((await source().detail(summary)).captain).toEqual({
      status:"unavailable",reason:"The remote captain’s membership in this project could not be verified.",
    })
    remoteMembership=true
    captainOnLocal=true
    expect(await ask("projects.followup",{...send,requestID:"duplicate"})).toMatchObject({ok:false,error:{outcome:"not_started"}})
    expect((await source().detail(summary)).sessions.find(session=>session.id===captainID)?.sourceID).toBe("local")
    captainOnRemote=false
    expect(await ask("projects.followup",{...send,requestID:"moved"})).toMatchObject({
      ok:false,error:{outcome:"not_started",message:expect.stringContaining("captain changed")},
    })
    remoteOffline=true
    expect((await source().detail(summary)).sessions.find(session=>session.id===localID)?.sourceID).toBe("local")
    expect(await ask("projects.followup",{...send,requestID:"offline"})).toMatchObject({ok:false,error:{outcome:"not_started"}})
    expect(prompts).toHaveLength(1)
  } finally {await bridge.close()}
})

test("native project creation and empty-state action expose the linked local session identity",async()=>{
  const inbox=aggregateInbox([{id:"local",label:"local",discover:async()=>({}) as never}])
  const calls:unknown[]=[]
  const bridge=createBridge({inbox,projects:{
    list:async()=>[],detail:async()=>({sessions:[],tasks:[]}),
    create:async({slug})=> slug==="partial"
      ? {path:"projects/partial",sessionWarning:"Project created; session link unconfirmed."}
      : {path:`projects/${slug}`,sessionID:"ses_starter"},
    createSession:async input=>{
      calls.push(input)
      if(input.requestID==="unconfirmed") throw new ProjectSessionUnconfirmed("Session exists; check its project link.")
      return {sessionID:"ses_second"}
    },
  }})
  const ask=(id:string,method:string,params:unknown)=>bridge.handle({id,method,params})
  expect(await ask("1","projects.create",{slug:"alpha",title:"Alpha"})).toMatchObject({
    ok:true,result:{path:"projects/alpha",sessionID:identity("local","session","ses_starter")}})
  expect(await ask("2","projects.create",{slug:"partial",title:"Partial"})).toMatchObject({
    ok:true,result:{path:"projects/partial",sessionWarning:"Project created; session link unconfirmed."}})
  const input={path:"projects/alpha",requestID:"second-session"}
  expect(await ask("3","projects.session.create",input)).toMatchObject({
    ok:true,result:{sessionID:identity("local","session","ses_second")}})
  expect(await ask("4","projects.session.create",{...input,path:"projects/../other"})).toMatchObject({
    ok:false,error:{outcome:"not_started"}})
  expect(calls).toEqual([input])
  expect(await ask("5","projects.session.create",{...input,requestID:"unconfirmed"})).toMatchObject({
    ok:false,error:{outcome:"unknown",message:"Session exists; check its project link."}})
})
