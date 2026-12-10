import {describe,expect,test} from "bun:test"
import {projectSource,type ProjectReader} from "../../src/projects/source"
import {projectRoot} from "../../src/plugin/adapters"
import type {Connection} from "../../src/inbox/client"

const summary={path:"projects/example",name:"Example",status:"in-progress",open:2,active:1,closed:4}
const project={...summary,sessions:[{id:"ses_member",title:"Old title"},{id:"ses_missing",title:"Saved title"}],
  tasks:[{id:"t1",title:"A task",status:"in_progress",deps:["t0"],claimed_by_sessions:["ses_task","ses_member"]}]}
function fixture() {
  const calls:{cwd:string;args:string[]}[]=[]
  const state={active:{ses_member:{type:"running"}} as Record<string,{type:"running"}>,forms:[] as {sessionID:string}[],permissions:[] as {sessionID:string}[],failActive:false,failForms:false,failJobs:false,
    jobs:[] as {sessionID:string;status:string;kind:string;childSessionID?:string}[],jobReads:0}
  const connection={
    directory:"/connection",
    client:{
      experimental:{job:{list:async(input:{status:string})=>{
        expect(input).toEqual({status:"running"})
        state.jobReads++
        if(state.failJobs) throw Error("offline")
        return state.jobs
      }}},
      rpc:()=>({projectRoot:async()=>({root:"/configured"})}),
      session:{
        get:async({sessionID}:{sessionID:string})=>{
          if(sessionID==="ses_missing") throw Error("not found")
          return {id:sessionID,title:`Live ${sessionID}`,location:{directory:"/native"}}
        },
        active:async()=>{if(state.failActive) throw Error("offline");return state.active},
      },
      form:{list:async()=>{if(state.failForms) throw Error("unavailable");return {data:state.forms}}},
      permission:{request:{list:async()=>({data:state.permissions})}},
    },
  }
  const read:ProjectReader=async(cwd,args)=>{
    calls.push({cwd,args})
    return {version:1,ok:true,data:args[0]==="list"?{projects:[{...project,taskCounts:{open:2,in_progress:1,closed:4}}]}:{project}}
  }
  const source=projectSource(async()=>connection as unknown as Connection,read)
  return {source,connection,read,calls,state}
}
describe("read-only projects",()=>{
  test("a linked designation wins over recency, agent role and other memberships", async()=>{
    const f=fixture()
    const source=projectSource(async()=>f.connection as unknown as Connection,async(_,args)=>{
      const p={...project,mainSessionID:"ses_missing",taskCounts:{open:2,in_progress:1,closed:4}}
      return {version:1,ok:true,data:args[0]==="list"?{projects:[p]}:{project:p}}
    })
    for (const data of [(await source.list())[0]!.outline!,await source.detailPreview!(summary),await source.detail(summary)]) {
      expect(data.mainSessionID).toBe("ses_missing")
      expect(data.sessions[0]?.id).toBe("ses_missing")
    }
  })
  test("only a unique linked root Manager can supply a missing designation",async()=>{
    for(const mode of ["single","multiple","unavailable","archived","child"]) {
      const f=fixture()
      f.connection.client.session.get=async({sessionID})=>{
        if(mode==="unavailable" && sessionID==="ses_member") throw Error("offline")
        return {id:sessionID,title:sessionID,location:{directory:"/native"},
          agent:sessionID==="ses_member"&&mode!=="multiple"?"worker":"Manager",
          ...(mode==="child"?{parentID:"ses_parent"}:{}),time:mode==="archived"?{archived:1}:{}}
      }
      const data=await f.source.detail(summary)
      expect(data.mainSessionID).toBe(mode==="single"?"ses_missing":undefined)
    }
  })
  test("native detail reads survive a quick switch and share the original A request",async()=>{
    const f=fixture(), hold=Promise.withResolvers<void>(), started=Promise.withResolvers<void>()
    const paths:string[]=[]
    const read:ProjectReader=async(cwd)=>{
      const path=cwd.endsWith("/example")?summary.path:"projects/other"
      paths.push(path)
      if(path===summary.path) {started.resolve();await hold.promise}
      return {version:1,ok:true,data:{project:{...project,path,tasks:[],sessions:[]}}}
    }
    const source=projectSource(async()=>f.connection as unknown as Connection,read,undefined,undefined,{retainDetails:true})
    const first=source.detail(summary)
    await started.promise
    try {
      await source.detail({...summary,path:"projects/other"})
      const again=source.detail(summary)
      hold.resolve()
      expect(await again).toEqual(await first)
      expect(paths).toEqual([summary.path,"projects/other"])
    } finally {hold.resolve()}
  })

  test("a native bridge configured for another vault cannot populate its project cache",async()=>{
    const f=fixture()
    f.connection.client.rpc=()=>({projectRoot:async()=>({root:import.meta.dir})})
    const source=projectSource(async()=>f.connection as unknown as Connection,f.read,undefined,undefined,{expectedRoot:process.cwd()})
    await expect(source.preview!()).rejects.toThrow("different project workspaces")
    expect(f.calls).toHaveLength(0)
  })

  test("catalog and task previews do not wait for live activity or duplicate pj reads",async()=>{
    const f=fixture()
    const hold=Promise.withResolvers<Map<string,number>>()
    const source=projectSource(async()=>f.connection as unknown as Connection,f.read,()=>hold.promise)
    const full=source.list()
    try {
      expect((await source.preview!())[0]?.name).toBe("Example")
      const [preview,live]=await Promise.all([source.detailPreview!(summary),source.detail(summary)])
      expect(preview.tasks).toEqual(live.tasks)
      expect(preview.sessions[0]).toMatchObject({title:"Old title",status:"unknown"})
      expect(f.calls.map(c=>c.args[0])).toEqual(["list","show"])
    } finally {hold.resolve(new Map());await full}
  })
  test("sessions show latest execution first, ignoring passive views and putting missing activity last",async()=>{
    const f=fixture()
    const get=f.connection.client.session.get
    f.connection.client.session.get=async input=>({...await get(input),time:input.sessionID==="ses_member"
      ? {created:5,idle:20,viewed:999} : {created:2,busy:32,viewed:2}})
    const detail=await f.source.detail(summary)
    expect(detail.sessions.map(s=>s.id)).toEqual(["ses_task","ses_member","ses_missing"])
  })
  test("background shell and subagent jobs make only explicit owners working; ignores consumed states and outsiders",async()=>{
    const f=fixture()
    f.state.active={}
    f.state.jobs=[
      {kind:"shell",sessionID:"ses_task",status:"running"},
      {kind:"subagent",sessionID:"ses_member",childSessionID:"ses_missing",status:"running"},
      {kind:"shell",sessionID:"ses_outside",status:"running"},
    ]
    expect((await f.source.detail(summary)).sessions.map(s=>s.status)).toEqual(["working","unknown","working"])
    expect(f.state.jobReads).toBe(1)
    const ended=fixture();ended.state.active={}
    ended.state.jobs=[
      {kind:"shell",sessionID:"ses_task",status:"completed"},
      {kind:"subagent",sessionID:"ses_outside",childSessionID:"ses_member",status:"running"},
      {kind:"shell",sessionID:"ses_member",status:"cancelled"},
    ]
    expect((await ended.source.detail(summary)).sessions.map(s=>s.status)).toEqual(["idle","unknown","idle"])
  })
  test("waiting outranks background activity and job read failure yields unknown",async()=>{
    const f=fixture();f.state.failJobs=true;f.state.forms=[{sessionID:"ses_member"}]
    const result=await f.source.detail(summary)
    expect(result.sessions.map(s=>s.status)).toEqual(["waiting","unknown","unknown"])
    expect(result.warning).toContain("Background job status")
    const working=fixture();working.state.jobs=[{kind:"shell",sessionID:"ses_task",status:"running"}]
    working.state.forms=[{sessionID:"ses_task"}]
    expect((await working.source.detail(summary)).sessions.find(s=>s.id==="ses_task")?.status).toBe("waiting")
  })
  test("catalog counts only linked live sessions with the same status evidence as detail",async()=>{
    const f=fixture()
    const first={...project,sessions:[
      ...project.sessions,{id:"ses_idle",title:"Idle"},{id:"ses_member",title:"Duplicate member"},{id:"ses_build",title:"Build"},
    ],taskCounts:{open:2,in_progress:1,closed:4}}
    const second={...first,path:"projects/other",name:"Other",sessions:[{id:"ses_build",title:"Build"}],tasks:[]}
    const locations=new Map([
      ["ses_member","/a"],["ses_idle","/a"],["ses_build","/b"],["ses_task","/b"],["ses_outside","/outside"],
    ])
    let scans=0, activeReads=0
    const formReads:string[]=[],permissionReads:string[]=[]
    const source=projectSource(async()=>({
      ...f.connection,client:{
        ...f.connection.client,
        session:{
          get:async({sessionID}:{sessionID:string})=>{
            const directory=locations.get(sessionID)
            if(!directory) throw Error("not found")
            return {id:sessionID,title:sessionID,location:{directory}}
          },
          active:async()=>{activeReads++;return {ses_member:{type:"running"},ses_missing:{type:"running"},ses_task:{type:"running"}}},
          list:async({cursor}:{cursor?:string})=>{
            scans++
            return {data:[...locations].slice(cursor?3:0,cursor?5:3).map(([id,directory])=>({id,location:{directory}})),
              cursor:{next:cursor?null:"next"}}
          },
        },
        form:{list:async({location:{directory}}:{location:{directory:string}})=>{
          formReads.push(directory)
          return {data:directory==="/a"?[{sessionID:"ses_member"}]:[]}
        }},
        permission:{request:{list:async({location:{directory}}:{location:{directory:string}})=>{
          permissionReads.push(directory)
          return {data:directory==="/a"?[{sessionID:"ses_member"}]:[]}
        }}},
      },
    }) as unknown as Connection,async(_,args)=>({
      version:1,ok:true,data:args[0]==="list"?{projects:[first,second]}:{project:first},
    }))
    f.state.jobs=[
      {sessionID:"ses_build",status:"running",kind:"shell"},
      {sessionID:"ses_idle",status:"completed",kind:"shell"},
      {sessionID:"ses_outside",childSessionID:"ses_idle",status:"running",kind:"subagent"},
    ]
    expect((await source.preview!()).map(p=>p.live)).toEqual([undefined,undefined])
    expect((await source.list()).map(p=>[p.path,p.live])).toEqual([
      ["projects/example",{waiting:1,working:1}],["projects/other",{waiting:0,working:1}],
    ])
    expect(scans).toBe(2)
    expect(activeReads).toBe(1)
    expect(f.state.jobReads).toBe(1)
    expect(formReads.sort()).toEqual(["/a","/b"])
    expect(permissionReads.sort()).toEqual(["/a","/b"])
    const detail=await source.detail(summary)
    expect(Object.fromEntries(detail.sessions.map(s=>[s.id,s.status]))).toEqual({
      ses_member:"waiting",ses_idle:"idle",ses_missing:"unknown",ses_build:"working",ses_task:"working",
    })
  })
  test("catalog preserves waiting evidence when execution evidence is unavailable",async()=>{
    const f=fixture()
    f.state.failActive=true
    f.state.permissions=[{sessionID:"ses_member"}]
    f.state.jobs=[{sessionID:"ses_missing",status:"running",kind:"shell"}]
    const source=projectSource(async()=>({
      ...f.connection,client:{
        ...f.connection.client,
        session:{...f.connection.client.session,list:async()=>({
          data:[{id:"ses_member",location:{directory:"/native"}}],cursor:{next:null},
        })},
      },
    }) as unknown as Connection,f.read)
    expect((await source.list())[0]?.live).toEqual({working:0,waiting:1})
  })
  test("sorts active tasks, attention, active projects, backlog, then done without detail reads",async()=>{
    const f=fixture()
    const rows=[
      ["done","done",0],["backlog","backlog",0],["working","in-progress",0],
      ["waiting","waiting",0],["active","in-progress",1],
    ].map(([name,status,active])=>({path:`projects/${name}`,name,status,taskCounts:{open:0,in_progress:active,closed:0}}))
    const source=projectSource(async()=>f.connection as unknown as Connection,async(_,args)=>{
      expect(args).toEqual(["list","--fields","path,name,status,taskCounts,sessions,tasks,mainSessionID","--json"])
      return {version:1,ok:true,data:{projects:rows}}
    })
    expect((await source.list()).map(p=>p.name)).toEqual(["active","waiting","working","backlog","done"])
  })
  test("configured root, compact counts, live titles and task-only owners",async()=>{
    const f=fixture()
    const catalog=await f.source.list()
    expect(catalog).toMatchObject([summary])
    expect(catalog[0]?.outline?.tasks[0]).toMatchObject({title:"A task",owners:["ses_task","ses_member"]})
    const result=await f.source.detail(summary)
    expect(result.tasks).toEqual([{id:"t1",title:"A task",status:"in_progress",deps:["t0"],owners:["ses_task","ses_member"]}])
    expect(result.sessions).toEqual([
      {id:"ses_member",title:"Live ses_member",status:"working",sourceID:"local"},
      {id:"ses_missing",title:"Saved title",status:"unknown"},
      {id:"ses_task",title:"Live ses_task",status:"idle",sourceID:"local"},
    ])
    expect(f.calls).toEqual([{cwd:"/configured",args:["list","--fields","path,name,status,taskCounts,sessions,tasks,mainSessionID","--json"]},{cwd:"/configured/projects/example",args:["show","--json"]}])
  })
  test("native form or permission wins over running; failures never masquerade as idle",async()=>{
    const f=fixture()
    f.state.forms=[{sessionID:"ses_member"}]
    f.state.permissions=[{sessionID:"ses_task"}]
    f.state.failActive=true
    const result=await f.source.detail(summary)
    expect(result.sessions.map(s=>s.status)).toEqual(["waiting","unknown","waiting"])
    expect(result.warning).toContain("Live execution status")
    const other=fixture();other.state.failForms=true
    expect((await other.source.detail(summary)).sessions.every(s=>s.status==="unknown")).toBe(true)
  })
  test("refresh bursts share work",async()=>{
    const f=fixture()
    await Promise.all(Array.from({length:20},()=>f.source.list()))
    await Promise.all(Array.from({length:20},()=>f.source.detail(summary)))
    expect(f.calls.length).toBe(2)
  })
  test("rejects path traversal, invalid envelope and mismatched project",async()=>{
    const f=fixture()
    expect(()=>f.source.detail({...summary,path:"projects/../../escape"})).toThrow()
    const invalid=projectSource(async()=>f.connection as unknown as Connection,async()=>({version:1,ok:false,data:{},error:{code:"broken"}}))
    await expect(invalid.list()).rejects.toThrow("broken")
    const mismatch=projectSource(async()=>f.connection as unknown as Connection,async()=>({version:1,ok:true,data:{project:{...project,path:"projects/other"}}}))
    await expect(mismatch.detail(summary)).rejects.toThrow("different project")
  })
  test("legacy method fallback is explicit; arbitrary RPC failure does not silently switch roots",async()=>{
    const f=fixture()
    f.connection.client.rpc=()=>({projectRoot:async()=>{throw {type:"rpc.method_not_found"}}})
    const result=await f.source.detail(summary)
    expect(result.warning).toContain("Legacy plugin")
    expect(f.calls[0].cwd).toBe(`${process.env.INBOX_PROJECT_ROOT ?? "/connection"}/projects/example`)
    const other=fixture()
    other.connection.client.rpc=()=>({projectRoot:async()=>{throw {type:"rpc.invalid_output"}}})
    await expect(other.source.list()).rejects.toEqual({type:"rpc.invalid_output"})
    expect(other.calls).toHaveLength(0)
  })
  test("changing selection aborts outstanding detail IO",async()=>{
    const f=fixture()
    let started!:()=>void
    const ready=new Promise<void>(resolve=>{started=resolve})
    let aborted=false
    const read:ProjectReader=async(cwd,args,signal)=>{
      if(cwd.endsWith("/example")) return new Promise((_,reject)=>{
        started()
        signal.addEventListener("abort",()=>{aborted=true;reject(signal.reason)},{once:true})
      })
      return {version:1,ok:true,data:{project:{...project,path:"projects/other",tasks:[],sessions:[]}}}
    }
    const source=projectSource(async()=>f.connection as unknown as Connection,read)
    const first=source.detail(summary).catch(()=>null)
    await ready
    await source.detail({...summary,path:"projects/other"})
    await first
    expect(aborted).toBe(true)
  })
  test("root resolver shares attribution configuration precedence",()=>{
    const ctx={options:{projectRoot:"/configured"},location:{directory:"/location"}}
    expect(projectRoot(ctx as never)).toBe("/configured")
    expect(projectRoot({...ctx,options:{}} as never)).toBe(process.env.INBOX_PROJECT_ROOT ?? "/location")
  })
  test("native session lookup concurrency stays bounded for large memberships",async()=>{
    const f=fixture()
    let running=0,maximum=0
    f.connection.client.session.get=async({sessionID})=>{
      maximum=Math.max(maximum,++running)
      await Bun.sleep(2);running--
      return {id:sessionID,title:sessionID,location:{directory:"/native"}}
    }
    const source=projectSource(async()=>f.connection as unknown as Connection,async()=>({
      version:1,ok:true,data:{project:{...project,tasks:[],sessions:Array.from({length:70},(_,i)=>({id:`ses_${i}`,title:"saved"}))}},
    }))
    expect((await source.detail(summary)).sessions).toHaveLength(70)
    expect(maximum).toBeLessThanOrEqual(6)
  })
  test("a failed form probe still preserves successful permission evidence",async()=>{
    const f=fixture()
    f.state.failForms=true
    f.state.permissions=[{sessionID:"ses_member"}]
    const result=await f.source.detail(summary)
    expect(result.sessions.map(s=>s.status)).toEqual(["waiting","unknown","unknown"])
    expect(result.warning).toContain("Some pending forms/permissions are unavailable.")
  })
  test("switching selection interrupts every coalesced caller and stops queued probes",async()=>{
    const f=fixture()
    const signals:AbortSignal[]=[]
    let started!:()=>void
    const ready=new Promise<void>(resolve=>{started=resolve})
    // A non-cooperative transport must not keep an abandoned scan alive.
    f.connection.client.session.get=((_:unknown,{signal}:{signal:AbortSignal})=>{
      signals.push(signal)
      if(signals.length===6) started()
      return new Promise(()=>{})
    }) as typeof f.connection.client.session.get
    const source=projectSource(async()=>f.connection as unknown as Connection,async cwd=>({
      version:1,ok:true,data:{project:{...project,
        path:cwd.endsWith("/other")?"projects/other":project.path,tasks:[],
        sessions:cwd.endsWith("/other")?[]:Array.from({length:20},(_,i)=>({id:`ses_${i}`,title:"saved"})),
      }},
    }))
    const first=source.detail(summary).catch(()=>"cancelled")
    const shared=source.detail(summary).catch(()=>"cancelled")
    await ready
    expect((await source.detail({...summary,path:"projects/other"})).sessions).toEqual([])
    expect(await first).toBe("cancelled")
    expect(await shared).toBe("cancelled")
    expect(signals).toHaveLength(6)
    expect(signals.every(signal=>signal.aborted)).toBe(true)
  })
  test("selection cancelled during connection discovery never starts stale IO",async()=>{
    const f=fixture()
    let release!:(c:Connection)=>void
    let connections=0
    const source=projectSource(()=>{
      if(++connections===1) return new Promise(resolve=>{release=resolve})
      return Promise.resolve(f.connection as unknown as Connection)
    },async(cwd,args,signal)=>{
      expect(cwd).toEndWith("/other")
      return {version:1,ok:true,data:{project:{...project,path:"projects/other",tasks:[],sessions:[]}}}
    })
    const first=source.detail(summary).catch(()=>"cancelled")
    await source.detail({...summary,path:"projects/other"})
    expect(await first).toBe("cancelled")
    release(f.connection as unknown as Connection)
    await Bun.sleep(0)
    expect(connections).toBe(2)
  })
  test("job deadline degrades status even when the job transport ignores abort",async()=>{
    const f=fixture()
    let signal:AbortSignal|undefined
    f.connection.client.experimental.job.list=((_:unknown,options:{signal:AbortSignal})=>{
      signal=options.signal
      return new Promise(()=>{})
    }) as typeof f.connection.client.experimental.job.list
    f.state.forms=[{sessionID:"ses_member"}]
    const result=await f.source.detail(summary)
    expect(signal?.aborted).toBe(true)
    expect(result.sessions.map(s=>s.status)).toEqual(["waiting","unknown","unknown"])
    expect(result.warning).toContain("Background job status is unavailable.")
  },7000)
})
