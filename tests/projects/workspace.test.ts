import {describe,test,expect} from "bun:test"
import {mkdir,mkdtemp,readFile,realpath,rm,stat,symlink,writeFile} from "node:fs/promises"
import {tmpdir} from "node:os"
import {join} from "node:path"
import {execFile} from "node:child_process"
import {promisify} from "node:util"
import {makeProjectSource,projectSource,ProjectInputError,ProjectSessionUnconfirmed,type ProjectCaptain,type ProjectReader} from "../../src/projects/source"
import {parseActivity,readProjectActivity} from "../../src/projects/activity"
import type {Connection} from "../../src/inbox/client"
const run=promisify(execFile)
const p={path:"projects/example",name:"Example",status:"backlog",taskCounts:{open:0,in_progress:0,closed:0},sessions:[{id:"ses_member",title:"Member"}],tasks:[]}
const envelope=(data:unknown)=>({version:1,ok:true,data})
function fixture(){
  const prompts:any[]=[],pages:any[]=[]
  const c={directory:"/vault",client:{
    rpc:(definition:any)=>definition.id==="opencode.goal"?{get:async()=>({status:"paused",objective:"Finish"})}:{projectRoot:async()=>({root:"/vault"})},
    session:{list:async(input:any)=>{pages.push(input);return {data:[{id:"ses_member",time:{created:10,busy:30,idle:40,updated:999,viewed:999}}],cursor:{}}},
      get:async({sessionID}:any)=>({id:sessionID,title:"Member",time:{created:10},location:{directory:"/native"}}),
      active:async()=>({}),prompt:async(input:any)=>{prompts.push(input);return {id:input.id,sessionID:input.sessionID,payload:{text:input.text}}}},
    experimental:{job:{list:async()=>[]}},form:{list:async()=>({data:[]})},permission:{request:{list:async()=>({data:[]})}},
  }}
  const read:ProjectReader=async(_,args)=>envelope(args[0]==="list"?{projects:[p]}:{project:p})
  return {c:c as unknown as Connection,read,prompts,pages}
}
async function gitFixture(root:string) {
  const git=(...args:string[])=>run("git",args,{cwd:root}).then(({stdout})=>stdout)
  await git("init")
  await git("config","user.email","test@example.invalid")
  await git("config","user.name","Test")
  await writeFile(join(root,"seed"),"seed")
  await git("add","seed")
  await git("commit","-m","init")
  return git
}
function creationFixture(root:string) {
  const f=fixture()
  f.c.client.rpc=(()=>({projectRoot:async()=>({root})})) as any
  type Session = Awaited<ReturnType<Connection["client"]["session"]["get"]>>
  const sessions=new Map<string,Session>()
  const creates:string[]=[]
  const create:Connection["client"]["session"]["create"]=async input=>{
    const id=input?.id!,directory=input?.location?.directory!
    creates.push(id)
    if(!sessions.has(id)) sessions.set(id,{id,location:{directory},time:{created:123},metadata:input?.metadata} as Session)
    return sessions.get(id)!
  }
  f.c.client.session.create=create
  f.c.client.session.get=async({sessionID})=>{
    const session=sessions.get(sessionID)
    if(!session) throw {_tag:"SessionNotFoundError",sessionID,message:"Not found"}
    return session
  }
  f.c.client.session.list=async()=>({data:[...sessions.values()],cursor:{}})
  f.c.client.session.prompt=async()=>{throw Error("Session creation must not prompt")}
  const read:ProjectReader=async(cwd,args)=>JSON.parse((await run("pj",args,{cwd})).stdout)
  return {connection:async()=>f.c,read,c:f.c,creates,sessions,create}
}
describe("projects workspace backend",()=>{
  test("combines task/project commits and native execution; does not use viewed timestamps",async()=>{
    const f=fixture()
    const source=projectSource(async()=>f.c,f.read,async()=>new Map([[p.path,50.75]]))
    expect((await source.list())[0]?.activityAt).toBe(50)
    expect(f.pages).toHaveLength(1)
    expect((await projectSource(async()=>f.c,f.read).list())[0]?.activityAt).toBe(40)
    expect(parseActivity("@30\nprojects/example/.tickets/a.md\n@20\nprojects/example/README.md\n",[p.path]).get(p.path)).toBe(30000)
  })
  test("reads native goal at the session's location",async()=>{
    const f=fixture()
    expect((await projectSource(async()=>f.c,f.read).detail({...p,open:0,active:0,closed:0})).sessions[0]?.goal).toEqual({status:"paused",objective:"Finish"})
  })
  test("membership is fresh; task-only ownership is not delivery authority; stable input ID",async()=>{
    const f=fixture(),source=projectSource(async()=>f.c,f.read)
    const input={path:p.path,sessionID:"ses_member",text:"Continue",requestID:"gesture"}
    const first=await source.followup!(input),second=await source.followup!(input)
    expect(first).toEqual(second)
    expect(f.prompts[0].delivery).toBe("queue")
    await expect(source.followup!({...input,sessionID:"ses_task"})).rejects.toBeInstanceOf(ProjectInputError)
    await expect(source.followup!({...input,text:"Different"})).rejects.toBeInstanceOf(ProjectInputError)
    expect(f.prompts).toHaveLength(1)
  })
  test("captain detail uses only exact members and keeps main independent",async()=>{
    const f=fixture()
    const get=f.c.client.session.get
    type Session=Awaited<ReturnType<typeof get>>
    const capt=(id:string)=>({id,agent:"captain-fable",time:{created:10},location:{directory:"/native"}} as Session)
    type Scenario={mainSessionID?:string;other:"captain"|"manager"|"archive"|"child"|"missing"|"offline";member?:"manager";memberFirst?:boolean;expected:ProjectCaptain}
    const scenarios:Scenario[]=[
      {mainSessionID:"ses_member",other:"captain",expected:{status:"resolved",sessionID:"ses_member"}},
      {mainSessionID:"ses_member",other:"offline",expected:{status:"unavailable",reason:"The project captain could not be verified."}},
      {mainSessionID:"ses_member",other:"offline",memberFirst:true,expected:{status:"resolved",sessionID:"ses_member"}},
      {mainSessionID:"ses_other",other:"manager",expected:{status:"resolved",sessionID:"ses_member"}},
      {mainSessionID:"ses_other",other:"archive",expected:{status:"resolved",sessionID:"ses_member"}},
      {mainSessionID:"ses_other",other:"child",expected:{status:"resolved",sessionID:"ses_member"}},
      {mainSessionID:"ses_task",other:"captain",expected:{status:"ambiguous"}},
      {other:"captain",expected:{status:"ambiguous"}},
      {mainSessionID:"ses_member",other:"missing",expected:{status:"resolved",sessionID:"ses_member"}},
      {other:"missing",expected:{status:"unavailable",reason:expect.stringContaining("could not be found")}},
      {mainSessionID:"ses_other",other:"missing",expected:{status:"unavailable",reason:expect.stringContaining("could not be found")}},
      {other:"offline",expected:{status:"unavailable",reason:"The project captain could not be verified."}},
      {other:"manager",member:"manager",expected:{status:"none"}},
    ]
    for (const {member,other,mainSessionID,memberFirst,expected} of scenarios) {
      f.c.client.session.get=async({sessionID})=>{
        const session=capt(sessionID)
        if(sessionID==="ses_member") return member ? {...session,agent:"Manager"} as Session : session
        if(sessionID==="ses_task") return session
        switch(other) {
          case "captain": return session
          case "manager": return {...session,agent:"Manager"} as Session
          case "archive": return {...session,time:{...session.time,archived:0}}
          case "child": return {...session,parentID:"ses_parent"} as Session
          case "missing": throw {_tag:"SessionNotFoundError",sessionID}
          case "offline": throw Error("offline")
        }
      }
      const sessions=[{id:"ses_other",title:"Other"},...p.sessions]
      if(memberFirst) sessions.reverse()
      const read:ProjectReader=async()=>envelope({project:{...p,mainSessionID,sessions,
        tasks:[{id:"one",title:"Task",status:"open",deps:[],claimed_by_sessions:["ses_task"]}],
      }})
      const source=projectSource(async()=>f.c,read)
      const summary={...p,open:1,active:0,closed:0}
      expect((await source.detailPreview!(summary)).captain).toBeUndefined()
      const projection=await source.detail(summary)
      expect(projection.captain).toEqual(expected)
      if(mainSessionID==="ses_other") expect(projection.mainSessionID).toBe(mainSessionID)
      if(mainSessionID==="ses_task") expect(projection.mainSessionID).toBeUndefined()
    }
  })
  test("captain follow-up revalidates the pinned SID against fresh active pj and native state",async()=>{
    const f=fixture()
    const calls:string[][]=[]
    let active=true, main="ses_member", linked=true, offline=false, memberFirst=true, memberAgent="captain-sonnet", otherAgent="captain-fable"
    const get=f.c.client.session.get
    f.c.client.session.get=async(input,options)=>{
      if(offline && input.sessionID==="ses_other") throw Error("offline")
      return {...await get(input,options),agent:input.sessionID==="ses_member"?memberAgent:otherAgent} as Awaited<ReturnType<typeof get>>
    }
    const read:ProjectReader=async(_,args)=>{
      calls.push(args)
      const sessions=[...(linked?p.sessions:[]),{id:"ses_other",title:"Other"}]
      if(!memberFirst) sessions.reverse()
      const record={...p,mainSessionID:main||undefined,sessions}
      return envelope(args[0]==="show" ? {project:record} : {projects:active?[record]:[{...record,path:"projects/example/other"}]})
    }
    const source=projectSource(async()=>f.c,read)
    const summary={...p,open:0,active:0,closed:0}
    const input={path:p.path,sessionID:"ses_member",text:"Continue",requestID:"gesture",intent:"captain" as const}
    expect((await source.detail(summary)).captain).toEqual({status:"resolved",sessionID:input.sessionID})
    main="ses_other"
    await expect(source.followup!(input)).rejects.toThrow("captain changed")
    main=""
    await expect(source.followup!(input)).rejects.toThrow("multiple eligible captains")
    offline=true
    await expect(source.followup!(input)).rejects.toThrow("captain could not be verified")
    offline=false
    memberAgent=otherAgent="Manager"
    await expect(source.followup!(input)).rejects.toThrow("no longer has a linked root captain")
    memberAgent="captain-sonnet"
    linked=false
    await expect(source.followup!(input)).rejects.toThrow("no longer has a linked root captain")
    linked=true
    active=false
    await expect(source.followup!(input)).rejects.toThrow("Active project membership could not be verified")
    expect(f.prompts).toHaveLength(0)
    active=true
    expect(await source.followup!(input)).toMatchObject({status:"admitted"})
    main="ses_member"
    offline=true
    memberFirst=false
    await expect(source.followup!(input)).rejects.toThrow("captain could not be verified")
    memberFirst=true
    // A native read following the verified main never participates in admission.
    const later=await source.followup!({...input,requestID:"second"})
    expect(later.status).toBe("admitted")
    expect(f.prompts).toHaveLength(2)
    expect(f.prompts[0].sessionID).toBe(input.sessionID)
    expect(calls.slice(1).every(args=>args[0]==="list" && !args.includes("--archived"))).toBe(true)
  })
  test("transport loss is not retried and image-only input is accepted",async()=>{
    const f=fixture()
    f.c.client.session.prompt=async()=>{f.prompts.push("attempt");throw Error("lost")}
    const source=projectSource(async()=>f.c,f.read)
    await expect(source.followup!({path:p.path,sessionID:"ses_member",text:"Go",requestID:"once"})).rejects.toThrow("lost")
    await expect(source.followup!({path:p.path,sessionID:"ses_member",text:"Go",requestID:"once"})).rejects.toThrow("lost")
    expect(f.prompts).toHaveLength(1)
    const bytes=Buffer.alloc(24);Buffer.from("89504e470d0a1a0a","hex").copy(bytes)
    const g=fixture()
    await projectSource(async()=>g.c,g.read).followup!({path:p.path,sessionID:"ses_member",text:"",requestID:"image",images:[{name:"a.png",mime:"image/png",data:bytes.toString("base64")}]})
    expect(g.prompts[0].files).toHaveLength(1)
  })
  test("anchors on project follow-ups place numbered references in the queued prompt",async()=>{
    const f=fixture(),source=projectSource(async()=>f.c,f.read)
    const bytes=Buffer.alloc(24);Buffer.from("89504e470d0a1a0a","hex").copy(bytes)
    const image={id:"stable",name:"a.png",mime:"image/png" as const,data:bytes.toString("base64")}
    const input={path:p.path,sessionID:"ses_member",text:" See \uFFFC, page 4. ",requestID:"inline",images:[image]}
    const result=await source.followup!(input)
    expect(await source.followup!(input)).toEqual(result)
    await expect(source.followup!({...input,text:"Missing anchor"})).rejects.toThrow("unique image ID")
    expect(f.prompts).toHaveLength(1)
    expect(f.prompts[0].text).toBe(" See [attachment 1: a.png], page 4. ")
    expect(f.prompts[0].files[0].uri).toBe(`data:image/png;base64,${image.data}`)
  })
  test("preflight transport failure is definitely not started",async()=>{
    const f=fixture()
    f.c.client.session.get=async()=>{throw Error("offline")}
    await expect(projectSource(async()=>f.c,f.read).followup!({path:p.path,sessionID:"ses_member",text:"Go",requestID:"one"})).rejects.toBeInstanceOf(ProjectInputError)
    expect(f.prompts).toHaveLength(0)
  })
  for(const git of [false,true]) test(`creates titled project safely in disposable ${git?"git":"standalone"} vault`,async()=>{
    const root=await mkdtemp(join(tmpdir(),"projects-backend-"))
    try {
      if(git) await gitFixture(root)
      else await run("pj",["init","--workspace","--json"],{cwd:root})
      const {connection,read,c,create,creates}=creationFixture(root)
      const source=projectSource(connection,read)
      expect(await source.list()).toEqual([])
      const title='A "$&" title'
      c.client.session.create=async input=>{
        const directory=await realpath(join(root,"projects/new-project"))
        expect(input?.location?.directory).toBe(directory)
        const note=await readFile(join(directory,"README.md"),"utf8")
        expect(note).toContain(`title: ${JSON.stringify(title)}`)
        if(git) expect((await run("git",["show","HEAD:projects/new-project/README.md"],{cwd:root})).stdout).toBe(note)
        return create(input)
      }
      const created=await source.create!({title,slug:"new-project"})
      expect(created).toEqual({path:"projects/new-project",sessionID:creates[0]})
      expect((await source.list())[0]?.name).toBe(title)
      expect(await readFile(join(root,"projects/new-project/README.md"),"utf8")).toContain(`title: ${JSON.stringify(title)}`)
      const project=(await source.list())[0]!
      expect(project.outline?.mainSessionID).toBe(creates[0]!)
      expect((await source.detail(project)).mainSessionID).toBe(creates[0]!)
      expect((await source.detail(project)).sessions.map(s=>s.id)).toEqual([creates[0]!])
      await expect(source.create!({title:"Overwrite",slug:"new-project"})).rejects.toBeInstanceOf(ProjectInputError)
      expect(creates).toHaveLength(1)
      expect((await readProjectActivity(root,["projects/new-project"],AbortSignal.timeout(5000))).size).toBe(1)
    } finally {await rm(root,{recursive:true,force:true})}
  },15_000)
  test("preflight and a definitive pj refusal do not leave a project folder",async()=>{
    const root=await mkdtemp(join(tmpdir(),"projects-preflight-"))
    try {
      await gitFixture(root)
      const {connection}=creationFixture(root),input={title:"Example",slug:"example"}
      const offline=projectSource(connection,async()=>{throw Error("pj unavailable")})
      await expect(offline.create!(input)).rejects.toBeInstanceOf(ProjectInputError)
      await expect(stat(join(root,"projects"))).rejects.toMatchObject({code:"ENOENT"})
      await writeFile(join(root,".git/pj.lock"),"")
      const locked=projectSource(connection)
      await expect(locked.create!(input)).rejects.toBeInstanceOf(ProjectInputError)
      await expect(stat(join(root,"projects/example"))).rejects.toMatchObject({code:"ENOENT"})
    } finally {await rm(root,{recursive:true,force:true})}
  })
  for(const reconciled of [true,false]) test(`lost pj reply with ${reconciled?"reconciled":"stale"} index`,async()=>{
    const root=await mkdtemp(join(tmpdir(),"projects-lost-reply-"))
    try {
      const git=await gitFixture(root)
      const {connection,read,creates}=creationFixture(root),input={title:"A real title",slug:"example"}
      const path="projects/example"
      let writes=0
      const source=projectSource(connection,async(cwd,args,signal)=>{
        const reply=await read(cwd,args,signal)
        if(args[0]!=="init") return reply
        writes++
        if(!reconciled) await git("update-index","--force-remove","--",`${path}/README.md`,`${path}/.tickets/.gitkeep`)
        throw Error("pj reply lost")
      })
      if(reconciled) {
        expect(await source.create!(input)).toEqual({path,sessionID:creates[0]})
        expect(await git("show",`HEAD:${path}/README.md`)).toContain('title: "A real title"')
      } else {
        await expect(source.create!(input)).rejects.toThrow()
        expect(await git("show",`HEAD:${path}/README.md`)).toContain('title: "example"')
        expect(creates).toHaveLength(0)
      }
      await expect(source.create!(input)).rejects.toBeInstanceOf(ProjectInputError)
      expect(writes).toBe(1)
    } finally {await rm(root,{recursive:true,force:true})}
  },15_000)
  test("does not confirm a title saved only in the Git worktree",async()=>{
    const root=await mkdtemp(join(tmpdir(),"projects-title-rejected-"))
    try {
      const git=await gitFixture(root)
      await git("config","core.hooksPath",".githooks")
      await mkdir(join(root,".githooks"))
      await writeFile(join(root,".githooks/pre-commit"),`#!/bin/sh
! git show :projects/example/README.md | grep -q '^title: "A real title"$'
`,{mode:0o755})
      const {connection,creates}=creationFixture(root)
      const source=projectSource(connection),input={title:"A real title",slug:"example"}
      const path="projects/example/README.md"
      await expect(source.create!(input)).rejects.toThrow("not fully committed")
      expect(await readFile(join(root,path),"utf8")).toContain('title: "A real title"')
      expect(await git("show",`HEAD:${path}`)).toContain('title: "example"')
      expect(creates).toHaveLength(0)
      await expect(source.create!(input)).rejects.toBeInstanceOf(ProjectInputError)
    } finally {await rm(root,{recursive:true,force:true})}
  })
  test("lets a real pj initialization finish after the former 10-second cutoff",async()=>{
    const root=await mkdtemp(join(tmpdir(),"projects-slow-hook-"))
    try {
      const git=await gitFixture(root)
      await git("config","core.hooksPath",".githooks")
      await mkdir(join(root,".githooks"))
      await writeFile(join(root,".githooks/pre-commit"),`#!/bin/sh
if [ ! -e .git/slow-hook-ran ]; then
  touch .git/slow-hook-ran
  sleep 11
fi
`,{mode:0o755})
      await writeFile(join(root,"seed"),"unrelated stage")
      await git("add","seed")
      const {connection,creates}=creationFixture(root)
      const source=projectSource(connection)
      expect(await source.create!({title:"Slow hook",slug:"slow-hook"})).toEqual({path:"projects/slow-hook",sessionID:creates[0]})
      expect(await git("log","-3","--format=%s")).toBe(`pj: session link ${creates[0]}\nSet project title: slow-hook\npj: initialize projects/slow-hook\n`)
      expect(await git("status","--short","--untracked-files=no")).toBe("M  seed\n")
      await expect(stat(join(root,".git/index.lock"))).rejects.toMatchObject({code:"ENOENT"})
      await expect(stat(join(root,".git/pj.lock"))).rejects.toMatchObject({code:"ENOENT"})
    } finally {await rm(root,{recursive:true,force:true})}
  },30_000)

  test("creates a native session for an empty project and invalidates warm project caches",async()=>{
    const root=await mkdtemp(join(tmpdir(),"projects-direct-"))
    try {
      await gitFixture(root)
      await mkdir(join(root,p.path),{recursive:true})
      await run("pj",["init","--json"],{cwd:join(root,p.path)})
      const {connection,creates}=creationFixture(root)
      const source=projectSource(connection)
      const project=(await source.list())[0]!
      expect(await source.detail(project)).toEqual({tasks:[],sessions:[],captain:{status:"none"}})
      const input={path:p.path,requestID:"once"}
      const [first,replayed]=await Promise.all([source.createSession!(input),source.createSession!(input)])
      expect(first).toEqual(replayed)
      expect(await projectSource(connection).createSession!(input)).toEqual(first)
      expect(creates).toEqual([first.sessionID])
      expect((await source.detail(project)).sessions.map(s=>s.id)).toEqual([first.sessionID])
      expect((await source.list())[0]?.activityAt).toBeGreaterThan(0)
      expect((await source.createSession!({...input,requestID:"next"})).sessionID).not.toBe(first.sessionID)
    } finally {await rm(root,{recursive:true,force:true})}
  },15_000)

  test("rejects a fallback service root, a foreign workspace and non-exact or symlinked project paths",async()=>{
    const root=await mkdtemp(join(tmpdir(),"projects-misaddress-"))
    try {
      await gitFixture(root)
      const directory=join(root,p.path)
      await mkdir(join(directory,"child"),{recursive:true})
      await run("pj",["init","--json"],{cwd:directory})
      await symlink(directory,join(root,"projects/alias"))
      const nested=join(directory,"nested")
      await mkdir(join(nested,p.path),{recursive:true})
      await gitFixture(nested)
      await run("pj",["init","--json"],{cwd:join(nested,p.path)})
      const {connection,creates,c}=creationFixture(root)
      const source=projectSource(connection)
      for(const path of ["projects/alias",`${p.path}/child`,`${p.path}/nested/${p.path}`])
        await expect(source.createSession!({path,requestID:"no"})).rejects.toThrow("creation did not start")
      const wrongHost=makeProjectSource(async()=>({...c,service:{url:"https://other-host.invalid"}}))
      await expect(wrongHost.createSession!({path:p.path,requestID:"no"})).rejects.toBeInstanceOf(ProjectInputError)
      c.client.rpc=(()=>({projectRoot:async()=>{throw {type:"rpc.method_not_found"}}})) as any
      await expect(source.createSession!({path:p.path,requestID:"no"})).rejects.toThrow("Configured project root")
      expect(creates).toEqual([])
    } finally {await rm(root,{recursive:true,force:true})}
  },15_000)

  test("recovers both lost write replies via the exact native session and durable membership",async()=>{
    const root=await mkdtemp(join(tmpdir(),"projects-session-lost-"))
    try {
      await gitFixture(root)
      const {connection,read,c,create,creates}=creationFixture(root)
      c.client.session.create=async input=>{await create(input);throw Error("Native reply lost")}
      let links=0
      const source=projectSource(connection,async(cwd,args,signal)=>{
        const result=await read(cwd,args,signal)
        if(args[0]==="session" && args[1]==="link") {links++;throw Error("pj reply lost")}
        return result
      })
      expect(await source.create!({title:"Example",slug:"example"})).toEqual({path:p.path,sessionID:creates[0]})
      expect(creates).toHaveLength(1)
      expect(links).toBe(1)
    } finally {await rm(root,{recursive:true,force:true})}
  },15_000)

  test("reports a durable project with a failed session link and recovers a known direct intent without creating again",async()=>{
    const root=await mkdtemp(join(tmpdir(),"projects-session-partial-"))
    try {
      await gitFixture(root)
      const {connection,read,creates}=creationFixture(root)
      let unavailable=true
      const source=projectSource(connection,async(cwd,args,signal)=>{
        if(unavailable && args[0]==="session" && args[1]==="link") throw Error("pj write unavailable")
        return read(cwd,args,signal)
      })
      const created=await source.create!({title:"Example",slug:"example"})
      expect(created).toEqual({path:p.path,sessionOutcome:"unknown",sessionWarning:expect.stringContaining(creates[0]!)})
      const project=(await source.list())[0]!
      expect((await source.detail(project)).sessions).toEqual([])
      const input={path:p.path,requestID:"recover-initial"}
      await expect(source.createSession!(input)).rejects.toBeInstanceOf(ProjectSessionUnconfirmed)
      unavailable=false
      expect(await source.createSession!(input)).toEqual({sessionID:creates[0]})
      expect(await source.createSession!(input)).toEqual({sessionID:creates[0]})
      expect(creates).toHaveLength(1)
      unavailable=true
      const direct={path:p.path,requestID:"direct"}
      await expect(source.createSession!(direct)).rejects.toBeInstanceOf(ProjectSessionUnconfirmed)
      unavailable=false
      expect(await source.createSession!(direct)).toEqual({sessionID:creates[1]})
      expect(creates).toHaveLength(2)
    } finally {await rm(root,{recursive:true,force:true})}
  },20_000)

  test("rejects a misaddressed native response and detects a link saved only in the working tree",async()=>{
    const root=await mkdtemp(join(tmpdir(),"projects-session-uncommitted-"))
    try {
      const git=await gitFixture(root)
      const {connection,c,create,creates}=creationFixture(root)
      c.client.session.create=async input=>({...await create(input),location:{directory:root} as any})
      const source=projectSource(connection)
      const created=await source.create!({title:"Example",slug:"example"})
      expect(created).toEqual({path:p.path,sessionOutcome:"unknown",sessionWarning:expect.stringContaining("did not match")})
      c.client.session.create=create
      await git("config","core.hooksPath",".githooks")
      await mkdir(join(root,".githooks"))
      await writeFile(join(root,".githooks/pre-commit"),"#!/bin/sh\nexit 1\n",{mode:0o755})
      const input={path:p.path,requestID:"failed-hook"}
      await expect(source.createSession!(input)).rejects.toThrow("project link and main designation could not be confirmed")
      const notePath=`${p.path}/README.md`
      expect(await readFile(join(root,notePath),"utf8")).toContain(creates[0]!)
      expect(await git("show",`HEAD:${notePath}`)).not.toContain(creates[0]!)
      await expect(source.createSession!(input)).rejects.toThrow("project link and main designation could not be confirmed")
      expect(creates).toHaveLength(1)
    } finally {await rm(root,{recursive:true,force:true})}
  },15_000)

  test("distinguishes a definite automatic preflight failure from an ambiguous native write",async()=>{
    const root=await mkdtemp(join(tmpdir(),"projects-session-outcome-"))
    try {
      await run("pj",["init","--workspace","--json"],{cwd:root})
      const {connection,c,create,creates,sessions}=creationFixture(root)
      const get=c.client.session.get
      c.client.session.get=async()=>{throw Error("Read unavailable")}
      const source=projectSource(connection)
      expect(await source.create!({title:"Example",slug:"example"})).toEqual({
        path:p.path,sessionOutcome:"not_started",sessionWarning:expect.stringContaining("no new session was requested"),
      })
      expect(creates).toHaveLength(0)
      c.client.session.get=get
      let restore=()=>{}
      c.client.session.create=async input=>{
        const session=await create(input)
        sessions.delete(session.id)
        restore=()=>{sessions.set(session.id,session)}
        throw Error("Native write response lost")
      }
      await expect(source.createSession!({path:p.path,requestID:"original"})).rejects.toBeInstanceOf(ProjectSessionUnconfirmed)
      restore()
      expect(await source.createSession!({path:p.path,requestID:"new-press"})).toEqual({sessionID:creates[0]})
      expect(await source.createSession!({path:p.path,requestID:"original"})).toEqual({sessionID:creates[0]})
      expect(creates).toHaveLength(1)
    } finally {await rm(root,{recursive:true,force:true})}
  },15_000)
})
