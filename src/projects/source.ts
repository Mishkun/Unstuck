import { execFile } from "node:child_process"
import { constants, lstatSync, realpathSync } from "node:fs"
import { promisify } from "node:util"
import { createHash } from "node:crypto"
import { lstat, mkdir, open, readFile, realpath, rmdir } from "node:fs/promises"
import { isSessionNotFoundError } from "@opencode/client"
import { Service, fallback } from "@opencode/client/service"
import { Goal } from "@opencode/schema/goal"
import { imagesSchema, imageFiles, orderedReplyText, type ReplyImage } from "../replies/images"
import { isAbsolute, resolve } from "node:path"
import { z } from "zod"
import { Effect, Result, Semaphore } from "effect"
import type { Connection } from "../inbox/client"
import { InboxRpc } from "../plugin/rpc"
import { projectCache, projectIO, projectPromise } from "./io"
import { projectEnvironment } from "./environment"
import { sessionActivityStatus } from "../inbox/sender-status"
import { readProjectActivity, readProjectHeaders, readWorkContext, type ProjectActivity, type ProjectActivityData } from "./activity"
import { contextChangeInput, projectPath, projectWorkContext, projectWorkStore, workChangeInput, workState, workStatus, type ParkedWork, type WorkContext, type WorkState } from "./work"
import { nativeProjectFiles, nativeProjectReader, nativeProjectRequest } from "./native"

type ProjectLive = {working:number;waiting:number}
export type ProjectSummary = {path:string;name:string;status:string;open:number;active:number;closed:number;activityAt?:number;live?:ProjectLive;outline?:ProjectDetail;workState?:WorkState;parkedUntil?:number}
export type ProjectTask = {id:string;title:string;status:string;deps:string[];owners:string[]}
export type ProjectSession = {id:string;title:string;status:string;sourceID?:string;goal?:{status:string;objective:string}}
export type ProjectCaptain = {status:"resolved";sessionID:string} | {status:"none"|"ambiguous"} | {status:"unavailable";reason?:string}
type ProjectFollowup = {path:string;sessionID:string;text:string;requestID:string;images?:ReplyImage[];intent?:"captain"}
type ProjectAdmission = {status:"admitted";inputID:string}
export type ProjectDetail = {tasks:ProjectTask[];sessions:ProjectSession[];mainSessionID?:string;captain?:ProjectCaptain;warning?:string;workContext?:WorkContext}
type DetailRead = {fresh?:boolean;onLocal?:(detail:ProjectDetail)=>void}
export type ProjectSource = {list():Promise<ProjectSummary[]>;detail(project:ProjectSummary,options?:DetailRead):Promise<ProjectDetail>;
  savedPreview?():Promise<ProjectSummary[]|undefined>;
  preview?():Promise<ProjectSummary[]>; detailPreview?(project:ProjectSummary):Promise<ProjectDetail>;
  parked?():Promise<ParkedWork[]>;
  changeWork?(input:z.infer<typeof workChangeInput>):Promise<{state:WorkState; parked?:ParkedWork; warning?:string}>;
  changeContext?(input:z.infer<typeof contextChangeInput>):Promise<WorkContext>;
  followup?(input:ProjectFollowup):Promise<ProjectAdmission>;
  followupOnSource?(sourceID:string,input:ProjectFollowup & {intent:"captain"}):Promise<ProjectAdmission>;
  create?(input:{title:string;slug:string}):Promise<{path:string;sessionID?:string;sessionWarning?:string;sessionOutcome?:"not_started"|"unknown"}>;
  createSession?(input:{path:string;requestID:string}):Promise<{sessionID:string}>}
export class ProjectInputError extends Error {}
export class ProjectSessionUnconfirmed extends Error {}
export const projectCreateInput=z.strictObject({title:z.string().trim().min(1).max(200).refine(v=>! /[\r\n\0]/.test(v)),slug:z.string().regex(/^[a-z0-9]+(?:-[a-z0-9]+)*$/).max(100)})

const run = promisify(execFile)
function lastSessionActivity(time?: {created:number; busy?:number; idle?:number}) {
  return Math.max(time?.created ?? 0, time?.busy ?? 0, time?.idle ?? 0)
}

function readLiveStatus(
  c:Connection, locations:Map<string,string>, warnings?:Set<string>,
) {
  return Effect.gen(function*(){
    const pending=new Set<string>(), unread=new Set<string>()
    yield* Effect.forEach(new Set(locations.values()),directory=>Effect.gen(function*(){
      const results=yield* Effect.all([
        Effect.result(projectIO(signal=>c.client.form.list({location:{directory}},{signal}))),
        Effect.result(projectIO(signal=>c.client.permission.request.list({location:{directory}},{signal}))),
      ],{concurrency:"unbounded"})
      for(const result of results) {
        if(result._tag==="Success") for(const item of result.success.data) pending.add(item.sessionID)
        else {unread.add(directory);warnings?.add("Some pending forms/permissions are unavailable.")}
      }
    }),{concurrency:6,discard:true})
    // Read execution and background jobs last. Job ownership is explicit:
    // a subagent job belongs to its sessionID and not to childSessionID.
    const [active,jobs]=yield* Effect.all([
      Effect.result(projectIO(signal=>c.client.session.active({signal}))),
      Effect.result(projectIO(signal=>c.client.experimental.job.list({status:"running"},{signal})).pipe(Effect.timeout(5000))),
    ],{concurrency:"unbounded"})
    if(Result.isFailure(active)) warnings?.add("Live execution status is unavailable.")
    if(Result.isFailure(jobs)) warnings?.add("Background job status is unavailable.")
    const runningJobs=Result.isSuccess(jobs)
      ? new Set(jobs.success.filter(job=>job.status==="running").map(job=>job.sessionID)) : undefined
    return (id:string)=>{
      const directory=locations.get(id)
      const waiting=pending.has(id) ? true : directory && !unread.has(directory) ? false : undefined
      return sessionActivityStatus(waiting,Result.isSuccess(active) ? active.success[id]?.type==="running" : undefined,runningJobs?.has(id))
    }
  })
}
async function stopProjectWork(c:Connection, sessions:string[]) {
  if(!sessions.length) return true
  const members=new Set(sessions)
  const [active,jobs]=await Promise.allSettled([
    c.client.session.active({signal:AbortSignal.timeout(4000)}),
    c.client.experimental.job.list({status:"running"},{signal:AbortSignal.timeout(4000)}),
  ])
  const attempts=await projectPromise(Effect.forEach([
    ...sessions.filter(sessionID=>active.status==="rejected" || active.value[sessionID]?.type==="running")
      .map(sessionID=>()=>c.client.session.interrupt({sessionID,resume:false},{signal:AbortSignal.timeout(4000)})),
    ...(jobs.status==="fulfilled" ? jobs.value.filter(job=>job.status==="running" && members.has(job.sessionID))
      .map(job=>()=>c.client.experimental.job.cancel({id:job.id},{signal:AbortSignal.timeout(4000)})) : []),
  ], stop=>Effect.result(projectIO(async()=>{await stop()})),{concurrency:8}))
  return jobs.status==="fulfilled" && attempts.every(Result.isSuccess)
}
const pathSchema = projectPath
export const projectSessionCreateInput = z.strictObject({path:pathSchema,requestID:z.string().min(1).max(256)})
const sid = z.string().regex(/^ses_[A-Za-z0-9]+$/)
const base = z.object({path:pathSchema,name:z.string(),status:z.string(),mainSessionID:sid.optional()})
const count = z.number().int().nonnegative()
const task = z.object({id:z.string(),title:z.string(),status:z.enum(["open","in_progress","closed"]),deps:z.array(z.string()),claimed_by_sessions:z.array(sid)})
const summary = base.extend({taskCounts:z.object({open:count,in_progress:count,closed:count}),tasks:z.array(task).optional(),sessions:z.array(z.object({id:sid,title:z.string().optional()})).optional()})
const detail = base.extend({tasks:z.array(task),sessions:z.array(z.object({id:sid,title:z.string()}))})
const captainRecord = z.object({path:pathSchema,status:z.string(),mainSessionID:sid.optional(),sessions:z.array(z.object({id:sid}))})
const parking = z.object({path:pathSchema,until:z.number().optional(),sessions:z.array(sid)})
const nativeWorkList = z.object({states:z.array(z.object({path:pathSchema,state:workState,until:z.number().optional()})),parked:z.array(parking)})
const nativeWorkChange = z.union([z.object({state:workState,parked:parking.optional(),shared:z.boolean().optional()}),z.object({rejected:z.string()})])
const taskRow=(t:z.infer<typeof task>):ProjectTask=>({id:t.id,title:t.title,status:t.status,deps:t.deps,owners:t.claimed_by_sessions})
const previewSession=(s:{id:string;title?:string}):ProjectSession=>({id:s.id,title:s.title||s.id,status:"unknown"})
type Member = {id:string;title?:string}
type NativeSession = Awaited<ReturnType<Connection["client"]["session"]["get"]>>
type KnownProjectSession = {status:"known";session:NativeSession;sourceID:string;connection:Connection}
type SessionResolution = KnownProjectSession | {status:"missing"|"unavailable"}
type CaptainResolution = Extract<ProjectCaptain,{status:"unavailable"}> | {status:"none"|"ambiguous"} |
  {status:"resolved";recipient:KnownProjectSession}
const captainUnverified={status:"unavailable",reason:"The project captain could not be verified."} as const

// Prefer the designated eligible captain, then require a unique eligible linked root.
// Check members in pj order: errors before a qualifying main block the lookup.
function projectCaptain(project:z.infer<typeof captainRecord>,native:(id:string)=>Effect.Effect<SessionResolution>) {
  return Effect.gen(function*():Effect.fn.Return<CaptainResolution> {
    if(!project.path.startsWith("projects/")) return {status:"unavailable"}
    const candidates:KnownProjectSession[]=[]
    let missing=false
    for(const {id} of project.sessions) {
      const result=yield* native(id)
      if(result.status==="missing") {
        missing=true
        if(id===project.mainSessionID) break
        continue
      }
      if(result.status!=="known") return captainUnverified
      const {session}=result
      if(!session.agent?.startsWith("captain-")) continue
      if(!session.time) return captainUnverified
      if(session.time.archived!=null || session.parentID) continue
      if(id===project.mainSessionID) return {status:"resolved",recipient:result}
      candidates.push(result)
    }
    if(missing) return {status:"unavailable",reason:"A linked session could not be found on any configured host; the captain could not be verified."}
    if(candidates.length>1) return {status:"ambiguous"}
    return candidates.length ? {status:"resolved",recipient:candidates[0]!} : {status:"none"}
  })
}

function readNativeSession(c:Connection,sessionID:string) {
  return projectIO(signal=>c.client.session.get({sessionID},{signal})).pipe(Effect.timeout(5000))
}

type ProjectHost = {id:string;connect:()=>Promise<Connection>}

function lookupSession(sourceID:string,connection:Connection,sessionID:string) {
  return readNativeSession(connection,sessionID).pipe(
    Effect.map((session):SessionResolution=>session?.id===sessionID && isAbsolute(session.location?.directory ?? "")
      ? {status:"known",session,sourceID,connection}
      : {status:"unavailable"}),
    Effect.catch((error):Effect.Effect<SessionResolution>=>Effect.succeed(
      isSessionNotFoundError(error) && error.sessionID===sessionID ? {status:"missing"} : {status:"unavailable"})),
  )
}

function sessionResolver(local:Connection, remotes:ProjectHost[], verifyUnique=false) {
  const connections=new Map<string,Promise<Connection>>()
  function connect(host:ProjectHost) {
    let pending=connections.get(host.id)
    if(!pending) {
      pending=projectPromise(projectIO(host.connect).pipe(Effect.timeout(5000)))
      connections.set(host.id,pending)
    }
    return pending
  }
  return (sessionID:string,verifiedLocal?:SessionResolution):Effect.Effect<SessionResolution>=>Effect.gen(function*(){
    const localMatch=verifiedLocal ?? (yield* lookupSession("local",local,sessionID))
    // An exact local session can open a local terminal regardless of the
    // remote service. Captain admission needs a unique host for the raw SID.
    if(localMatch.status==="unavailable" || (localMatch.status==="known" && !verifyUnique)) return localMatch
    const remoteLookups=remotes.map(host=>projectIO(()=>connect(host)).pipe(
      Effect.flatMap(connection=>lookupSession(host.id,connection,sessionID)),
      Effect.catch(()=>Effect.succeed({status:"unavailable"} as const)),
    ))
    const remoteMatches=yield* Effect.all(remoteLookups,{concurrency:"unbounded"})
    const matches=[localMatch,...remoteMatches]
    // When resolving a remote row or verifying admission, require one exact
    // match and explicit not-found results from the other sources.
    const found=matches.filter(match=>match.status==="known")
    if(found.length===1 && matches.every(match=>match.status!=="unavailable")) return found[0]!
    return {status:matches.every(match=>match.status==="missing") ? "missing" : "unavailable"}
  })
}

function verifyCaptainProject(path:string,captain:CaptainResolution):Effect.Effect<CaptainResolution> {
  if(captain.status!=="resolved" || captain.recipient.sourceID==="local") return Effect.succeed(captain)
  // PJ stores raw SIDs. Remote GET alone does not establish that the SID
  // belongs to this project on that host.
  const {connection,session}=captain.recipient
  const unavailable={status:"unavailable",reason:"The remote captain’s membership in this project could not be verified."} as const
  return projectIO(signal=>connection.attribution(session.id,signal)).pipe(
    Effect.timeout(5000),
    Effect.map(owner=>owner.sessionStatus==="known" && owner.projectStatus==="ok" && owner.projects.some(project=>project.path===path)
      ? captain : unavailable),
    Effect.catch(()=>Effect.succeed(unavailable)),
  )
}

function isRootManager(s:{agent?:string;parentID?:string;time?:{archived?:number}}) {
  return s.agent==="Manager" && !s.parentID && !s.time?.archived
}
function projectMain(members:Member[],designated:string|undefined,managers?:Set<string>) {
  if(designated) return members.some(s=>s.id===designated)?designated:undefined
  const candidates=members.filter(s=>managers?.has(s.id))
  return candidates.length===1?candidates[0]!.id:undefined
}
function sessionOutline(project:{sessions:Member[];mainSessionID?:string},managers?:Set<string>) {
  const mainSessionID=projectMain(project.sessions,project.mainSessionID,managers)
  const sessions=project.sessions.map(previewSession)
  if(!mainSessionID) return {sessions}
  return {mainSessionID,sessions:mainFirst(sessions,mainSessionID)}
}
function mainFirst<T extends {id:string}>(sessions:T[],mainSessionID:string|undefined) {
  if(!mainSessionID) return sessions
  return sessions.sort((a,b)=>Number(b.id===mainSessionID)-Number(a.id===mainSessionID))
}
const envelope = z.object({version:z.literal(1),ok:z.boolean(),data:z.record(z.string(),z.unknown()),error:z.object({code:z.string()}).optional()})
const initEnvelope = envelope.extend({write:z.object({state:z.string()})})
const workspaceSchema = z.object({root:z.string(),storage:z.enum(["git","files"])})

/** Separate transport for tests. Never pair a remote connection with local filesystem IO. */
export type ProjectReader = (cwd:string,args:string[],signal:AbortSignal) => Promise<unknown>
const readPj: ProjectReader = async (cwd,args,signal) => {
  const write = args[0]==="init" || (args[0]==="session" && args[1]==="link")
  try {
    const {stdout} = await run(process.env.OPENCODE_PJ_BIN || "pj",args,{
      cwd,maxBuffer:16*1024*1024,env:projectEnvironment(),
      // Killing pj after Git advances HEAD can strand both locks and the old index.
      ...(write?{}:{signal,timeout:10_000}),
    })
    return JSON.parse(stdout)
  } catch(error) {
    const exit=error as {code?:number|string;stdout?:string}
    if(write && typeof exit.code==="number" && exit.stdout) {
      const reply=initEnvelope.safeParse(JSON.parse(exit.stdout))
      if(reply.success && !reply.data.ok) return reply.data
    }
    throw error
  }
}
function data(value:unknown) {
  const result = envelope.parse(value)
  if (!result.ok) throw Error(`pj read failed: ${result.error?.code ?? "unknown"}`)
  return result.data
}

/** Uncached server-side inspection for an agent decision tied to one project. */
export async function inspectSettlementProject(root:string,path:string,sessionID:string,read:ProjectReader=readPj) {
  if(!projectPath.parse(path).startsWith("projects/") || !isAbsolute(root))
    throw new ProjectInputError("Settlement requires an active project path and an absolute project root")
  const canonical=await realpath(root), directory=resolve(canonical,path), note=resolve(directory,"README.md")
  const fileVersion=()=>{
    if(realpathSync(note)!==note) throw new ProjectInputError("Project path changed")
    const folder=lstatSync(directory,{bigint:true}), file=lstatSync(note,{bigint:true})
    if(!folder.isDirectory() || !file.isFile() || file.nlink!==1n) throw new ProjectInputError("Project path changed")
    return [folder.dev,folder.ino,folder.birthtimeNs,folder.ctimeNs,file.dev,file.ino,file.birthtimeNs,file.ctimeNs].join(":")
  }
  const before=fileVersion()
  const assertCurrent=()=>{
    if(fileVersion()!==before) throw new ProjectInputError("Project note changed; request a fresh decision")
  }
  const [workspace,project]=await Promise.all([
    read(directory,["root","--json"],AbortSignal.timeout(6000)),
    read(directory,["show","--json"],AbortSignal.timeout(6000)),
  ])
  const snapshot=z.record(z.string(),z.unknown()).parse(data(project).project)
  const record=detail.extend({notePath:z.string()}).parse(snapshot)
  if(workspaceSchema.parse(data(workspace)).root!==canonical ||
      record.path!==path || record.notePath!==`${path}/README.md` || !record.sessions.some(session=>session.id===sessionID))
    throw new ProjectInputError("Publishing session is not a member of this exact project workspace and path")
  assertCurrent()
  const version=createHash("sha256").update(JSON.stringify([before,record.status,snapshot.tasks])).digest("hex")
  return {canonical,version,status:record.status,assertCurrent}
}

function creationGit(root:string,args:string[],write=false) {
  // Match pj: inherited Git overrides must never redirect commands to another index or repo.
  const env=Object.fromEntries(Object.entries(projectEnvironment()).filter(([key])=>!key.startsWith("GIT_")))
  return run("git",args,{cwd:root,env:{...env,GIT_OPTIONAL_LOCKS:"0",GIT_LITERAL_PATHSPECS:"1"},
    ...(write?{}:{timeout:10_000})}).then(({stdout})=>stdout)
}

async function openCreationFile(path:string,mode:number) {
  if(await realpath(path)!==path) throw Error("Project creation path changed")
  const file=await open(path,mode|constants.O_NOFOLLOW|constants.O_NONBLOCK)
  try {
    const info=await file.stat()
    if(info.isFile() && info.nlink===1 && info.size<32768) return file
    throw Error("Project creation file changed")
  } catch(error) {
    await file.close()
    throw error
  }
}

async function readCreationFile(path:string) {
  const file=await openCreationFile(path,constants.O_RDONLY)
  try {return await file.readFile("utf8")} finally {await file.close()}
}

const isMissing=(error:unknown)=>(error as NodeJS.ErrnoException).code==="ENOENT"

async function createProject(root:string,{slug,title}:z.infer<typeof projectCreateInput>,read:ProjectReader) {
  const path=`projects/${slug}`,notePath=`${path}/README.md`,keepPath=`${path}/.tickets/.gitkeep`
  const directory=resolve(root,path),note=resolve(root,notePath),keep=resolve(root,keepPath)
  const initMessage=`pj: initialize ${path}`,titleMessage=`Set project title: ${slug}`
  let git:boolean
  try {
    const workspace=workspaceSchema.parse(
      data(await read(root,["root","--json"],AbortSignal.timeout(10_000))))
    if(workspace.root!==root) throw new ProjectInputError("Configured project root is not the pj workspace root")
    git=workspace.storage==="git"
    const projects=resolve(root,"projects")
    const parent=await lstat(projects).catch(error=>{if(!isMissing(error)) throw error})
    if(parent && !parent.isDirectory()) throw new ProjectInputError("Projects path must be a directory without symlinks")
    const existing=await lstat(directory).catch(error=>{if(!isMissing(error)) throw error})
    if(existing) throw new ProjectInputError("Project slug already exists")
    if(git) {
      const [status,index]=await Promise.all([
        creationGit(root,["status","--porcelain=v1","--untracked-files=all","--",path]),
        creationGit(root,["ls-files","--",path]),
      ])
      if(status || index) throw new ProjectInputError("Project path is already tracked or has pending Git changes")
    }
    if(!parent) await mkdir(projects).catch(error=>{if((error as NodeJS.ErrnoException).code!=="EEXIST") throw error})
    if(await realpath(projects)!==projects) throw new ProjectInputError("Projects path must be a directory without symlinks")
    await mkdir(directory)
  } catch(error) {
    if(error instanceof ProjectInputError) throw error
    if((error as NodeJS.ErrnoException).code==="EEXIST") throw new ProjectInputError("Project slug already exists")
    throw new ProjectInputError("Project workspace or pj is unavailable; creation did not start")
  }

  const owned=await lstat(directory)
  const assertDirectory=async()=>{
    const current=await lstat(directory)
    if(!current.isDirectory() || current.ino!==owned.ino || current.dev!==owned.dev || await realpath(directory)!==directory)
      throw Error("Project creation directory changed")
  }
  const confirm=async(expected:string,message:string)=>{
    await assertDirectory()
    if(await readCreationFile(note)!==expected || await readCreationFile(keep)!=="") throw Error("Project creation bytes differ")
    if(git) {
      // The commit alone is insufficient: pj may advance HEAD and fail to reconcile the real index.
      const [committed,staged,committedKeep,stagedKeep,status,subject]=await Promise.all([
        creationGit(root,["show",`HEAD:${notePath}`]),
        creationGit(root,["show",`:${notePath}`]),
        creationGit(root,["show",`HEAD:${keepPath}`]),
        creationGit(root,["show",`:${keepPath}`]),
        creationGit(root,["status","--porcelain=v1","--untracked-files=all","--",path]),
        creationGit(root,["log","-1","--format=%s","--",notePath]),
      ])
      if(committed!==expected || staged!==expected || committedKeep || stagedKeep || status || subject.trim()!==message)
        throw Error("Project creation is not fully committed")
    }
    const project=base.parse(data(await read(directory,["show","--json"],AbortSignal.timeout(10_000))).project)
    if(project.path!==path) throw Error("pj returned a different project")
  }
  // Do not retry init. If its result is lost, inspect only this exclusively created path.
  const reply=await read(directory,["init","--json"],new AbortController().signal)
    .then(value=>initEnvelope.safeParse(value)).catch(()=>undefined)
  if(reply?.success && !reply.data.ok && reply.data.write.state==="not_written") {
    await assertDirectory()
    await rmdir(directory) // Never remove content from a partially initialized or replaced project.
    throw new ProjectInputError("pj could not start project creation; inspect the workspace before trying again")
  }
  await assertDirectory()
  const original=await readCreationFile(note)
  const slugTitle=`title: ${JSON.stringify(slug)}`
  // Verify the exact initialization before editing: a similar existing note is not enough.
  const initialized=original.match(/^---\ntype: project\n[^\n]+\nstatus: backlog\nareas: \[\]\nopencode_sessions: \[\]\nupdated: \d{4}-\d{2}-\d{2}\n---\n$/)?.[0]
  if(!initialized || original.split("\n")[2]!==slugTitle) throw Error("Project initialization is unconfirmed")
  await confirm(original,initMessage)
  const titleValue=JSON.stringify(title).replace(/[\u007f-\u009f\u2028\u2029]/g,character=>`\\u${character.charCodeAt(0).toString(16).padStart(4,"0")}`)
  const updated=original.replace(`\n${slugTitle}\n`,()=>`\ntitle: ${titleValue}\n`)
  if(updated!==original) {
    const file=await openCreationFile(note,constants.O_RDWR)
    try {
      if(await file.readFile("utf8")!==original) throw Error("Project note changed during creation")
      const bytes=Buffer.from(updated)
      const {bytesWritten}=await file.write(bytes,0,bytes.length,0)
      if(bytesWritten!==bytes.length) throw Error("Project title write incomplete")
      await file.truncate(bytes.length)
      await file.sync()
    } finally {await file.close()}
    if(git) {
      // Command failure is ambiguous (e.g. a hook exited after the ref advanced).
      // Confirm the exact title operation, never rerun the commit.
      await creationGit(root,["commit","--only","-m",titleMessage,"--",notePath],true).catch(()=>undefined)
    }
    await confirm(updated,titleMessage)
  }
  return {path,owned}
}

type ProjectDirectory = {dev:number;ino:number}
const sameDirectory = (a:ProjectDirectory,b:ProjectDirectory) => a.dev===b.dev && a.ino===b.ino
const sessionIntentKey = "opencode-async-inbox.project-session"

function matchesService(c:Connection,local:Awaited<ReturnType<typeof Service.discover>>) {
  return local && local.url===c.service?.url && local.auth?.type===c.service.auth?.type &&
    local.auth?.username===c.service.auth?.username && local.auth?.password===c.service.auth?.password
}
async function verifyLocalService(c:Connection) {
  // An SSH transport can itself expose a loopback URL. Match the discovered
  // local service and its auth rather than inferring locality from the URL.
  if(!matchesService(c,await Service.discover()))
    throw new ProjectInputError("Project creation requires the registered local OpenCode service")
}
async function verifyNativeService(c:Connection,files:string) {
  const file=process.env.ASYNC_INBOX_SERVICE_FILE || fallback()
  if(!isAbsolute(file)) throw new ProjectInputError("Native Projects requires a private Core service registration")
  const registration=z.object({pid:z.number().int().positive(),url:z.string().url()})
    .parse(JSON.parse(await readFile(file,"utf8")))
  const url=new URL(registration.url)
  const mismatch="Native Projects and Core are connected to different services"
  if(registration.url!==c.service.url || !["http:","https:"].includes(url.protocol) ||
      !["127.0.0.1","[::1]","localhost"].includes(url.hostname) || url.username || url.password)
    throw new ProjectInputError(mismatch)
  const [ping,canonical,endpoint]=await Promise.all([
    nativeProjectRequest(files,"ping",{},AbortSignal.timeout(2500)),
    realpath(files),
    Service.discover({file}),
  ])
  if(!matchesService(c,endpoint) || ping.writer!==registration.pid || ping.files!==canonical)
    throw new ProjectInputError(mismatch)
}

async function createProjectSession(
  c:Connection,root:string,path:string,requestID:string|null,read:ProjectReader,owned:ProjectDirectory,nativeFiles?:string,
) {
  const directory=resolve(root,path), notePath=`${path}/README.md`
  const inspect=async()=>{
    const current=await lstat(directory)
    if(!current.isDirectory() || !sameDirectory(current,owned) || await realpath(directory)!==directory)
      throw Error("Project directory changed")
    const [workspaceReply,projectReply]=await Promise.all([
      read(directory,["root","--json"],AbortSignal.timeout(10_000)),
      read(directory,["show","--json"],AbortSignal.timeout(10_000)),
    ])
    const workspace=workspaceSchema.parse(data(workspaceReply))
    if(workspace.root!==root) throw Error("pj returned a different workspace")
    const project=detail.parse(data(projectReply).project)
    if(project.path!==path) throw Error("pj returned a different project")
    if(workspace.storage==="git") {
      // pj can report membership from bytes saved before a failed Git commit.
      // Confirm the same note in HEAD, the real index and the working tree.
      const [tree,index,working]=await Promise.all([
        creationGit(root,["rev-parse",`HEAD:${notePath}`]),
        creationGit(root,["rev-parse",`:${notePath}`]),
        creationGit(root,["hash-object","--",notePath]),
      ])
      if(tree!==index || tree!==working) throw Error("Project note has pending Git changes")
    }
    return project
  }
  await inspect().catch(()=>{
    throw new ProjectInputError("Exact project and saved note could not be verified; session creation did not start")
  })
  const fingerprint=createHash("sha256").update(JSON.stringify([sessionIntentKey,root,path,owned.dev,owned.ino,requestID])).digest("hex")
  const sessionID=`ses_${fingerprint.slice(0,26)}`
  const get=async()=>{
    try {return await c.client.session.get({sessionID},{signal:AbortSignal.timeout(5_000)})}
    catch(error) {
      if(isSessionNotFoundError(error) && error.sessionID===sessionID) return undefined
      throw error
    }
  }
  let session=await get().catch(()=>{
    throw new ProjectInputError("Could not check the intended native session; no new session was requested")
  })
  if(!session) {
    // The native API accepts a caller-selected SID. A repeated POST for the
    // same SID returns the existing session; check its ownership before linking.
    try {
      session=await c.client.session.create({id:sessionID,location:{directory},metadata:{[sessionIntentKey]:fingerprint}},
        {signal:AbortSignal.timeout(15_000)})
    } catch {
      session=await get().catch(()=>undefined)
    }
  }
  if(!session) throw new ProjectSessionUnconfirmed(`Native session creation could not be confirmed (intended ID ${sessionID}). Check OpenCode before starting another request.`)
  if(session.id!==sessionID || session.location?.directory!==directory || session.metadata?.[sessionIntentKey]!==fingerprint ||
      session.parentID || session.fork || session.time?.archived)
    throw new ProjectSessionUnconfirmed(`Native session did not match the requested project and creation intent (${sessionID}); project membership was not changed`)

  const linkError=()=>new ProjectSessionUnconfirmed(
    `Native session ${sessionID} exists, but its project ${requestID===null?"link and main designation":"link"} could not be confirmed. ${nativeFiles ? "Refresh Projects and check membership before starting another request." : `In ${path}, inspect pj show and any pending README changes, then use pj session link ${sessionID}${requestID===null?" --main":""} if needed.`}`,
  )
  try {
    const confirmed=(project:z.infer<typeof detail>)=>project.sessions.some(s=>s.id===sessionID)
      && (requestID!==null || project.mainSessionID===sessionID)
    if(!confirmed(await inspect())) {
      // A lost write reply is ambiguous. Read back once; never replay the write here.
      const link=nativeFiles
        ? nativeProjectRequest(root,"consumer.projects.link",{path,sessionID,title:session.title,main:requestID===null})
        : read(directory,["session","link",sessionID,...(requestID===null?["--main"]:[]),"--json"],new AbortController().signal)
      await link.catch(()=>undefined)
      if(!confirmed(await inspect())) throw Error("Project membership or main designation not confirmed")
    }
  } catch {throw linkError()}
  return {sessionID}
}

type ProjectReadOptions = {expectedRoot?:string; retainDetails?:boolean; workStateDirectory?:string; remoteHosts?:ProjectHost[]; nativeFiles?:string}
export function makeProjectSource(connection:()=>Promise<Connection>, options?:ProjectReadOptions):ProjectSource {
  const nativeFiles = nativeProjectFiles()
  const requireLocal=nativeFiles ? (c:Connection)=>verifyNativeService(c,nativeFiles) : verifyLocalService
  return projectSource(connection,nativeFiles ? nativeProjectReader(nativeFiles) : readPj,readProjectActivity,requireLocal,{...options,nativeFiles})
}

/** Transport injection for tests; production uses makeProjectSource's local-service check. */
export function projectSource(
  connection:()=>Promise<Connection>,read:ProjectReader=readPj,readActivity:ProjectActivity=readProjectActivity,
  requireLocal:(c:Connection)=>Promise<void>=async()=>{},
  {expectedRoot,retainDetails,workStateDirectory,remoteHosts=[],nativeFiles}:ProjectReadOptions={},
):ProjectSource {
  const details=new Map<string,ReturnType<typeof detailReader>>()
  const detailSlots=Semaphore.makeUnsafe(2)
  const enrichmentSlots=Semaphore.makeUnsafe(2)
  let activityCache:{root:string;paths:string;at:number;data:ProjectActivityData}|undefined
  let nativeActivity:{root:string;membership:string;at:number;data:Map<string,number>;managers:Set<string>;locations:Map<string,string>}|undefined
  const admissions=new Map<string,{fingerprint:string;result:Promise<{status:"admitted";inputID:string}>}>()
  const sessionWrites=new Map<string,Promise<{sessionID:string}>>()
  const pendingSessions=new Map<string,{requestID:string|null;error:ProjectSessionUnconfirmed}>()
  const sessionRequests=new Map<string,string|null>()
  const legacyRoot = (c:Connection) => projectIO(signal =>
    c.client.rpc(InboxRpc).projectRoot({}, {location:{directory:c.directory},signal})
  ).pipe(
    Effect.flatMap(({root}) => Effect.try({try:()=>{
      if (!isAbsolute(root) || root.includes("\0")) throw Error("Project root must be absolute")
      return {root}
    },catch:error=>error})),
    Effect.catch(error => {
      const type=(error as {type?:string})?.type
      // Old installations do not expose this method. Other errors must surface.
      if (!["rpc.method_not_found","rpc.not_found","rpc.unavailable"].includes(type ?? "")) return Effect.fail(error)
      return Effect.try({try:()=>{
        const root=process.env.INBOX_PROJECT_ROOT ?? c.directory
        if (!isAbsolute(root)) throw Error("Project root must be absolute")
        return {root,warning:"Legacy plugin: using INBOX_PROJECT_ROOT or connection directory; configured root could not be read."}
      },catch:error=>error})
    }),
  )
  const root = (c:Connection) => (nativeFiles
    ? projectIO(async():Promise<{root:string;warning?:never}>=>({root:await realpath(nativeFiles)}))
    : legacyRoot(c)
  ).pipe(
    Effect.tap(config=>projectIO(async()=>{
      if (!expectedRoot) return
      const [expected,actual]=await Promise.all([realpath(expectedRoot),realpath(config.root)])
      if(expected!==actual) throw new ProjectInputError("The bridge and local service use different project workspaces")
    })),
  )
  const projectWorkspace = projectCache(Effect.gen(function*(){
    const c=yield* projectIO(connection)
    const config=yield* root(c)
    return {c,canonical:yield* projectIO(()=>realpath(config.root).catch(()=>resolve(config.root)))}
  }).pipe(Effect.timeout(2500)),3000)
  async function captainForSend(c:Connection,root:string,path:string) {
    if(!path.startsWith("projects/")) throw new ProjectInputError("An active project is required for a captain follow-up")
    const signal=AbortSignal.timeout(10_000)
    const record=captainRecord.safeParse(nativeFiles
      ? data(await read(resolve(root,path),["show","--json"],signal)).project
      : z.array(z.object({path:pathSchema}).passthrough())
        .parse(data(await read(root,["list","--fields","path,status,sessions,mainSessionID","--json"],signal)).projects)
        .find(project=>project.path===path))
    if(!record.success || record.data.path!==path)
      throw new ProjectInputError("Active project membership could not be verified; refresh Tasks")
    const captain=await projectPromise(projectCaptain(record.data,sessionResolver(c,remoteHosts,true)).pipe(
      Effect.flatMap(captain=>verifyCaptainProject(path,captain)),
      Effect.timeout(15_000),Effect.catch(()=>Effect.succeed(captainUnverified)),
    ))
    return {record:record.data,captain}
  }
  async function storeFor(root:string) {
    const canonical=await realpath(root).catch(()=>resolve(root))
    return projectWorkStore(canonical,workStateDirectory)
  }
  const getNativeWork=async(files:string)=>
    nativeWorkList.parse(await nativeProjectRequest(files,"consumer.work.list",{},AbortSignal.timeout(10_000)))
  async function currentWork(root:string,path:string,status:string) {
    if(nativeFiles) return (await getNativeWork(root)).states.find(row=>row.path===path)?.state
    return workStatus((await storeFor(root)).all().get(path),status)
  }
  const loadCatalog = Effect.gen(function*(){
    const c=yield* projectIO(connection)
    const config=yield* root(c)
    const value=yield* projectIO(signal=>read(config.root,["list","--fields","path,name,status,taskCounts,sessions,tasks,mainSessionID","--json"],signal))
    const projects=yield* Effect.try({try:()=>z.array(summary).parse(data(value).projects),catch:error=>error})
    return {c,config,projects}
  }).pipe(Effect.timeout(15_000))
  let catalog=projectCache(loadCatalog)
  function rows(projects:z.infer<typeof summary>[],edits:ProjectActivityData,activity:Map<string,number>,managers?:Set<string>,
    status?: (id:string)=>ReturnType<typeof sessionActivityStatus>) {
    const tier=(p:ProjectSummary)=>p.active>0?0:["blocked","waiting"].includes(p.status)?1:p.status==="done"?4:p.status==="backlog"?3:2
    return projects.map(p=>{
      const activityAt=Math.trunc(Math.max(edits.get(p.path)??0,...(p.sessions??[]).map(s=>activity.get(s.id)??0)))
      const outline=p.tasks && p.sessions ? {tasks:p.tasks.map(taskRow),...sessionOutline({...p,sessions:p.sessions},managers)} : undefined
      const live=status && {working:0,waiting:0}
      if(status && live) for(const id of new Set(p.sessions?.map(s=>s.id))) {
        const state=status(id)
        if(state==="working" || state==="waiting") live[state]++
      }
      return {path:p.path,name:nativeFiles ? p.name : edits.titles?.get(p.path)??p.name,status:p.status,open:p.taskCounts.open,active:p.taskCounts.in_progress,closed:p.taskCounts.closed,...(activityAt?{activityAt}:{}),...(outline?{outline}:{}),...(live?{live}:{})}
    }).sort((a,b)=>(b.activityAt??0)-(a.activityAt??0) || tier(a)-tier(b) || a.name.localeCompare(b.name) || a.path.localeCompare(b.path))
  }
  const loadPreview = Effect.gen(function*(){
    const {config,projects}=yield* catalog
    const headers=yield* projectIO(signal=>readProjectHeaders(config.root,projects.map(p=>p.path),signal))
    return rows(projects,headers,new Map())
  })
  const loadList = Effect.gen(function*(){
    const {c,config,projects}=yield* catalog
    const paths=projects.map(p=>p.path),key=JSON.stringify(paths)
    let edits:ProjectActivityData=new Map<string,number>()
    if(readActivity) {
      if(activityCache?.root===config.root && activityCache.paths===key && Date.now()-activityCache.at<30000) edits=activityCache.data
      else {
        edits=yield* projectIO(signal=>readActivity(config.root,paths,signal))
        activityCache={root:config.root,paths:key,at:Date.now(),data:edits}
      }
    }
    // One paginated native scan for all projects, never a full scan per project.
    // busy/idle are execution evidence; updated/viewed also change on passive reads.
    const members=new Set(projects.flatMap(p=>p.sessions?.map(s=>s.id)??[]))
    const membership=JSON.stringify([...members].sort())
    const cached=nativeActivity?.root===config.root && nativeActivity.membership===membership
      && Date.now()-nativeActivity.at<30000 ? nativeActivity : undefined
    const activity=cached?.data??new Map<string,number>()
    if(!cached) yield* projectIO(async signal=>{
      let cursor:string|undefined
      const managers=new Set<string>()
      const seen=new Set<string>()
      const locations=new Map<string,string>()
      do {
        const page=await c.client.session.list({limit:100,...(cursor?{cursor}:{})},{signal})
        for(const s of page.data) {
          if(isRootManager(s)) managers.add(s.id)
          if(s.location?.directory) locations.set(s.id,s.location.directory)
          const at=lastSessionActivity(s.time)
          if(Number.isFinite(at)) activity.set(s.id,at)
        }
        cursor=page.cursor.next??undefined
        if(cursor && seen.has(cursor)) throw Error("Repeated session cursor")
        if(cursor) seen.add(cursor)
      } while(cursor)
      nativeActivity={root:config.root,membership,at:Date.now(),data:activity,managers,locations}
    }).pipe(Effect.catch(()=>Effect.succeed(undefined)))
    const native=nativeActivity?.data===activity?nativeActivity:undefined
    const locations=new Map([...(native?.locations??[])].filter(([id])=>members.has(id)))
    const status=locations.size
      ? yield* readLiveStatus(c,locations).pipe(Effect.timeout(5500),Effect.catch(()=>Effect.succeed(undefined)))
      : undefined
    return rows(projects,edits,activity,native?.managers,status ?? (()=>"unknown"))
  }).pipe(Effect.timeout(15_000))
  let list=projectCache(loadList)
  let preview=projectCache(loadPreview)
  async function withWorkState(load:typeof list) {
    const [projects,{config}]=await Promise.all([projectPromise(load),projectPromise(catalog)])
    if(nativeFiles) {
      const {states}=await getNativeWork(config.root)
      const byPath=new Map(states.map(row=>[row.path,row]))
      return projects.map(project=>{
        const work=byPath.get(project.path)
        return work ? {...project,workState:work.state,...(work.until!==undefined ? {parkedUntil:work.until} : {})} : project
      })
    }
    const saved=(await storeFor(config.root)).all()
    return projects.map(project=>{
      const state=saved.get(project.path)
      if(!state?.state) return project
      const current=workStatus(state,project.status)
      return {...project,workState:current,...(current==="parked" && state?.until ? {parkedUntil:state.until} : {})}
    })
  }
  const invalidateProjects=()=>{
    catalog=projectCache(loadCatalog)
    preview=projectCache(loadPreview)
    list=projectCache(loadList)
    activityCache=undefined
    nativeActivity=undefined
    for (const entry of details.values()) entry.controller.abort()
    details.clear()
  }
  const mutationTarget=async()=>{
    try {
      const c=await connection()
      await requireLocal(c)
      const config=await projectPromise(root(c))
      if("warning" in config) throw new ProjectInputError("Configured project root is required for this action")
      return {c,canonical:await realpath(config.root)}
    } catch(error) {
      if(error instanceof ProjectInputError) throw error
      throw new ProjectInputError("Configured project root is unavailable; action did not start")
    }
  }
  const writeSession=async(c:Connection,root:string,path:string,requestID:string|null,owned?:ProjectDirectory)=>{
    const key=resolve(root,path)
    const previous=sessionWrites.get(key)
    // Serialize local PJ writes for this project. The deterministic native ID
    // and readback also reconcile replays from a different source instance.
    const result=(async()=>{
      await previous?.catch(()=>undefined)
      const target=owned ?? await lstat(key).catch(()=>{throw new ProjectInputError("Project directory is unavailable")})
      const scope=JSON.stringify([key,target.dev,target.ino])
      const replay=JSON.stringify([scope,requestID])
      const pending=pendingSessions.get(scope)
      // A new button press after a partial result resumes the known intent in
      // this source. Record its request ID so a replay still addresses that SID.
      const intent=sessionRequests.has(replay) ? sessionRequests.get(replay)! : pending ? pending.requestID : requestID
      sessionRequests.set(replay,intent)
      try {
        const linked=await createProjectSession(c,root,path,intent,read,target,nativeFiles)
        if(pending?.requestID===intent) pendingSessions.delete(scope)
        return linked
      } catch(error) {
        if(error instanceof ProjectSessionUnconfirmed) {
          if(!pending || pending.requestID===intent) pendingSessions.set(scope,{requestID:intent,error})
        } else if(pending?.requestID===intent) {
          // A recovery preflight cannot establish that the earlier write failed.
          throw pending.error
        }
        throw error
      }
    })()
    sessionWrites.set(key,result)
    try {return await result}
    finally {
      if(sessionWrites.get(key)===result) sessionWrites.delete(key)
      invalidateProjects()
    }
  }
  async function workTarget(path:string) {
    const {c,canonical}=await mutationTarget()
    const directory=resolve(canonical,path)
    try {
      if(await realpath(directory)!==directory) throw Error()
      const [workspaceReply,projectReply]=await Promise.all([
        read(directory,["root","--json"],AbortSignal.timeout(6000)),
        read(directory,["show","--json"],AbortSignal.timeout(6000)),
      ])
      const record=detail.parse(data(projectReply).project)
      if(record.path!==path || workspaceSchema.parse(data(workspaceReply)).root!==canonical) throw Error()
      return {c,canonical,record,store:projectWorkStore(canonical,workStateDirectory)}
    } catch {throw new ProjectInputError("Project membership could not be verified; refresh Projects")}
  }
  // Serialize the side effects: an owner resume cannot race a preceding park
  // from the same bridge while it is still requesting agent interruption.
  let workWrites=Promise.resolve<unknown>(undefined)
  function changeWork(input:z.infer<typeof workChangeInput>) {
    const result=workWrites.then(async()=>{
      const {path,expected,action,until,confirmed}=workChangeInput.parse(input)
      const state=({park:"parked",resume:"active",settle:"done",drop:"dropped"} as const)[action]
      if(nativeFiles) {
        const {c,canonical}=await mutationTarget()
        const result=nativeWorkChange.parse(await nativeProjectRequest(canonical,"consumer.work.change",{path,expected,action,until,confirmed}))
        if("rejected" in result) throw new ProjectInputError(result.rejected)
        if(result.state!==state || (state==="parked" ? result.parked?.path!==path : result.parked))
          throw Error("Could not verify the native work change")
        if(!result.parked) return {state}
        return parkReceipt(c,state,result.parked,!!result.shared)
      }
      const {c,canonical,record,store}=await workTarget(path)
      let exclusive:string[]=[]
      let shared=false
      if(action==="park") {
        if(until!==undefined && until<=Date.now()) throw new ProjectInputError("Choose a future park date")
        try {
          const value=await read(canonical,["list","--fields","path,name,status,taskCounts,sessions,tasks,mainSessionID","--json"],AbortSignal.timeout(6000))
          const others=z.array(summary).parse(data(value).projects).filter(project=>project.path!==path)
          if(others.some(project=>!project.sessions)) throw Error()
          const members=new Set(others.flatMap(project=>project.sessions!.map(session=>session.id)))
          exclusive=[...new Set(record.sessions.map(session=>session.id))].filter(id=>!members.has(id))
          shared=record.sessions.some(session=>members.has(session.id))
        } catch {throw new ProjectInputError("Could not verify which sessions belong only to this project; park did not start")}
      }
      store.update(path,saved=>{
        const current=workStatus(saved,record.status)
        if(current!==expected) throw new ProjectInputError("Work state changed; refresh Projects before acting")
        if(action==="resume" ? current==="active" : current==="done" || current==="dropped" || current===state)
          throw new ProjectInputError("This action is unavailable for the current work state")
        return {...saved,
          state:state==="active" && record.status!=="done" ? undefined : state,
          until:state==="parked" ? until : undefined,
          sessions:state==="parked" ? exclusive : undefined,
          reopened:state==="parked" && saved.state==="active" && record.status==="done" ? true : undefined,
          latestSettlement:undefined,
        }
      })
      if(action!=="park") return {state}
      return parkReceipt(c,state,{path,until,sessions:exclusive},shared)
    })
    workWrites=result.catch(()=>undefined)
    return result
  }
  function localParkSessions(c:Connection,sessions:string[]) {
    // The ledger supplies project-exclusive membership as raw SIDs. The bridge
    // labels them local, so both the mask and interruption need unique local ownership.
    const resolveSession=sessionResolver(c,remoteHosts,true)
    return projectPromise(Effect.forEach(new Set(sessions),id=>resolveSession(id).pipe(
      Effect.map(result=>result.status==="known" && result.sourceID==="local" && result.session.time?.archived==null ? [id] : []),
    ),{concurrency:6}).pipe(Effect.map(ids=>ids.flat()),Effect.timeout(15_000),Effect.catch(()=>Effect.succeed([]))))
  }
  async function parkReceipt(c:Connection,state:WorkState,parked:ParkedWork,shared:boolean) {
    const owned=nativeFiles ? await localParkSessions(c,parked.sessions) : parked.sessions
    const stopped=await stopProjectWork(c,owned) && owned.length===parked.sessions.length
    const warning=[
      shared ? "Shared sessions were left running." : "",
      !stopped ? "Could not confirm all project agents stopped." : "",
    ].filter(Boolean).join(" ")
    return {state,parked:{...parked,sessions:owned},...(warning?{warning}:{})}
  }
  const deliver=async(input:ProjectFollowup,sourceID:string):Promise<ProjectAdmission>=>{
    const parsed=z.object({path:pathSchema,sessionID:sid,text:z.string(),requestID:z.string().min(1).max(256),images:imagesSchema.optional(),intent:z.literal("captain").optional()}).refine(v=>v.text.trim().length>0 || !!v.images?.length).safeParse(input)
    if(!parsed.success) throw new ProjectInputError("Invalid project follow-up")
    const p=parsed.data
    const text=p.images?.some(image=>image.id !== undefined) ? p.text : p.text.trim()
    if(text.length>100000) throw new ProjectInputError("Invalid project follow-up")
    let deliveredText: string
    try { deliveredText=orderedReplyText(text,p.images) }
    catch(error) { throw new ProjectInputError((error as Error).message) }
    const {recipient,config}=await (async()=>{
      try {
        const c=await connection(),config=await projectPromise(root(c))
        if("warning" in config) throw new ProjectInputError("Configured project root is required for follow-up")
        if(nativeFiles) await requireLocal(c)
        if(p.intent==="captain") {
          const {record,captain}=await captainForSend(c,config.root,p.path)
          if(await currentWork(config.root,p.path,record.status)!=="active")
            throw new ProjectInputError("Bring back this work before sending a follow-up")
          if(captain.status==="unavailable")
            throw new ProjectInputError(`${captain.reason ?? captainUnverified.reason} Refresh Tasks before sending.`)
          if(captain.status!=="resolved")
            throw new ProjectInputError(captain.status==="none"
              ? "This project no longer has a linked root captain; refresh Tasks"
              : "This project has multiple eligible captains; refresh Tasks")
          const {recipient}=captain
          if(recipient.session.id!==p.sessionID || recipient.sourceID!==sourceID)
            throw new ProjectInputError("The project captain changed; refresh Tasks before sending")
          return {recipient:recipient.connection,config}
        }
        if(sourceID!=="local") throw new ProjectInputError("Follow-up unavailable for this project source")
        const record=detail.parse(data(await read(resolve(config.root,p.path),["show","--json"],AbortSignal.timeout(10000))).project)
        if(!nativeFiles && await currentWork(config.root,p.path,record.status)!=="active")
          throw new ProjectInputError("Bring back this work before sending a follow-up")
        if(record.path!==p.path || !record.sessions.some(s=>s.id===p.sessionID))
          throw new ProjectInputError("Session is no longer a project member")
        const selected=await projectPromise(sessionResolver(c,remoteHosts)(p.sessionID))
        if(selected.status!=="known" || selected.sourceID!==sourceID || selected.session.time?.archived!=null)
          throw new ProjectInputError("Session is unavailable")
        if(nativeFiles && await currentWork(config.root,p.path,record.status)!=="active")
          throw new ProjectInputError("Bring back this work before sending a follow-up")
        return {recipient:selected.connection,config}
      } catch(error) {
        if(error instanceof ProjectInputError) throw error
        throw new ProjectInputError("Project membership or native session could not be verified; refresh before sending")
      }
    })()
    // Keep local admission IDs stable for in-flight gestures from previous bridges.
    const scope=sourceID==="local" ? ["project-followup"] : ["project-followup",sourceID]
    const inputID="msg_"+createHash("sha256").update(JSON.stringify([...scope,config.root,p.path,p.sessionID,p.requestID])).digest("hex").slice(0,26)
    const fingerprint=createHash("sha256").update(JSON.stringify([text,p.images??[]])).digest("hex")
    const previous=admissions.get(inputID)
    if(previous) {
      if(previous.fingerprint!==fingerprint) throw new ProjectInputError("Request ID was already used with different content")
      return previous.result
    }
    // Native idempotency owns replay/conflict detection; never retry a failed admission.
    const result=(async()=>{
      const admitted=await recipient.client.session.prompt({sessionID:p.sessionID,id:inputID,text:deliveredText,delivery:"queue",...(p.images?.length?{files:imageFiles(p.images)}:{})},{signal:AbortSignal.timeout(15000)})
      if(admitted.id!==inputID || admitted.sessionID!==p.sessionID || admitted.payload.text!==deliveredText) throw Error("Follow-up admission outcome unknown")
      return {status:"admitted" as const,inputID}
    })()
    admissions.set(inputID,{fingerprint,result})
    return result
  }
  return {
    list:()=>withWorkState(list),
    preview:()=>withWorkState(preview),
    async parked() {
      const {c,canonical}=await projectPromise(projectWorkspace)
      if(nativeFiles) {
        const {parked}=await getNativeWork(canonical)
        const owned=new Set(await localParkSessions(c,parked.flatMap(scope=>scope.sessions)))
        return parked.map(scope=>({...scope,sessions:scope.sessions.filter(id=>owned.has(id))}))
      }
      const saved=projectWorkStore(canonical,workStateDirectory).all()
      const now=Date.now()
      return [...saved].flatMap(([path,value])=>workStatus(value,"",now)==="parked"
        ? [{path,until:value.until,sessions:value.sessions??[]}] : [])
    },
    changeWork,
    async changeContext(input) {
      const {path,field,value}=contextChangeInput.parse(input)
      if(nativeFiles) {
        const {canonical}=await mutationTarget()
        const result=await nativeProjectRequest(canonical,"consumer.context.change",{path,field,value})
        if("rejected" in result) throw new ProjectInputError(result.rejected)
        return result
      }
      const {canonical,store}=await workTarget(path)
      const base=await readWorkContext(canonical,path,AbortSignal.timeout(5000))
      const options=(field==="goal" ? base?.goals : base?.fears) ?? []
      const chosen=value===null ? null : "custom" in value ? {text:value.custom,source:"owner"}
        : options.find(option=>option.source===value.option.source && option.text===value.option.text && option.reason===value.option.reason)
      if(chosen===undefined) throw new ProjectInputError("Project context changed; refresh before choosing")
      const next=store.update(path,saved=>({...saved,[field]:chosen}))
      return projectWorkContext(base,next)
    },
    async create(input) {
      const parsed=projectCreateInput.safeParse(input)
      if(!parsed.success) throw new ProjectInputError("Enter a title and a lowercase hyphenated slug")
      const {c,canonical}=await mutationTarget()
      const created = nativeFiles
        ? nativeProjectRequest(canonical, "consumer.projects.create", parsed.data).then(async receipt => {
            const path = `projects/${parsed.data.slug}`
            if (receipt.project !== path) throw Error("Could not verify the native project")
            const dir = await lstat(resolve(canonical,path))
            if (!dir.isDirectory()) throw Error("Missing new project folder")
            return {path,owned:{dev:dir.dev,ino:dir.ino}}
          })
        : createProject(canonical,parsed.data,read)
      const {path,owned}=await created.finally(invalidateProjects)
      try {return {path,...await writeSession(c,canonical,path,null,owned)}}
      catch(error) {
        return {
          path,sessionOutcome:error instanceof ProjectInputError ? "not_started" : "unknown",
          sessionWarning:error instanceof ProjectInputError || error instanceof ProjectSessionUnconfirmed
            ? error.message : "The new project session could not be confirmed.",
        }
      }
    },
    async createSession(input) {
      const parsed=projectSessionCreateInput.safeParse(input)
      if(!parsed.success) throw new ProjectInputError("Invalid project session request")
      const {c,canonical}=await mutationTarget()
      if(await currentWork(canonical,parsed.data.path,"")!=="active")
        throw new ProjectInputError("Bring back this work before starting another session")
      return writeSession(c,canonical,parsed.data.path,parsed.data.requestID)
    },
    followup:input=>deliver(input,"local"),
    followupOnSource:remoteHosts.length ? (sourceID,input)=>deliver(input,sourceID) : undefined,
    detail(project,options) { return forProject(project,options?.fresh).full(options?.onLocal) },
    detailPreview(project) { return forProject(project).preview() },
  }
  function forProject(project:ProjectSummary,fresh=false) {
    pathSchema.parse(project.path)
    const previous=details.get(project.path)
    if(fresh) previous?.controller.abort()
    const cached=fresh ? undefined : previous
    if(previous) details.delete(project.path)
    else if(details.size >= (retainDetails ? 8 : 1)) {
      const [old,entry]=details.entries().next().value!
      entry.controller.abort()
      details.delete(old)
    }
    const entry=cached ?? detailReader(project)
    details.set(project.path,entry)
    return entry
  }
  function detailReader(project:ProjectSummary) {
    const controller=new AbortController()
    const signal=controller.signal
    const record=projectCache(Effect.gen(function*(){
      const c=yield* projectIO(connection), config=yield* root(c)
      const value=yield* projectIO(signal=>read(resolve(config.root,project.path),["show","--json"],signal))
      const p=yield* Effect.try({try:()=>{
        const p=detail.parse(data(value).project)
        if(p.path!==project.path) throw Error("pj returned a different project")
        return p
      },catch:error=>error})
      return {c,config,p,tasks:p.tasks.map(taskRow)}
    }))
    const preview=()=>projectPromise(record.pipe(Effect.map(({p,tasks})=>({
      tasks,...sessionOutline(p),
    }))),signal)
    const local=projectCache(Effect.gen(function*(){
      const {c,config,p,tasks}=yield* record
      const warnings=new Set<string>("warning" in config?[config.warning]:[])
      const ids=[...new Set([...p.sessions.map(s=>s.id),...p.tasks.flatMap(t=>t.claimed_by_sessions)])]
      const sessionsByID=new Map<string,SessionResolution>()
      yield* Effect.forEach(ids,sessionID=>lookupSession("local",c,sessionID).pipe(Effect.tap(result=>Effect.sync(()=>{
        sessionsByID.set(sessionID,result)
      }))),{concurrency:6,discard:true})
      const locations=new Map<string,string>()
      const goals=new Map<string,{status:string;objective:string}>()
      for(const [id,resolved] of sessionsByID) {
        if(resolved.status==="known") locations.set(id,resolved.session.location.directory)
      }
      yield* Effect.forEach(locations,([sessionID,directory])=>projectIO(async signal=>{
        const goal=await c.client.rpc(Goal.Definition).get({sessionID},{location:{directory},signal})
        if(goal) goals.set(sessionID,{status:goal.status,objective:goal.objective})
      }).pipe(Effect.timeout(3000),Effect.catch(()=>Effect.sync(()=>{warnings.add("Some native goals are unavailable.")}))),{concurrency:6,discard:true})
      const status=locations.size
        ? yield* readLiveStatus(c,locations,warnings).pipe(Effect.timeout(5500),Effect.catch(()=>Effect.sync(()=>{
          warnings.add("Live execution status is unavailable.")
          return ()=>"unknown"
        })))
        : ()=>"unknown"
      return {c,config,p,tasks,ids,sessionsByID,goals,status,warnings}
    }).pipe(Effect.timeout(25_000),detailSlots.withPermits(1)))

    type Local = Effect.Success<typeof local>
    function projectDetail(snapshot:Local, sessionsByID:Map<string,SessionResolution>,
      statuses:Map<string,(id:string)=>string>, warnings:Set<string>, captain?:ProjectCaptain):ProjectDetail {
      const {p,tasks,ids,goals}=snapshot
      const titles=new Map(p.sessions.map(s=>[s.id,s.title]))
      const native=new Map([...sessionsByID.values()].filter(session=>session.status==="known").map(({session})=>[session.id,session]))
      const order=[...ids].sort((a,b)=>lastSessionActivity(native.get(b)?.time)-lastSessionActivity(native.get(a)?.time))
      const sessions=order.map(id=>{
        const resolved=sessionsByID.get(id)
        return {id,title:native.get(id)?.title || titles.get(id) || id,
          status:resolved?.status==="known" ? statuses.get(resolved.sourceID)?.(id) ?? "unknown" : "unknown",
          ...(resolved?.status==="known"?{sourceID:resolved.sourceID}:{}),...(goals.has(id)?{goal:goals.get(id)}:{})}
      })
      // Do not infer a Manager until outstanding remote membership is resolved.
      const managers=captain && p.sessions.every(s=>native.has(s.id)||sessionsByID.get(s.id)?.status==="missing")
        ? new Set([...native].filter(([,session])=>isRootManager(session)).map(([id])=>id)) : undefined
      const mainSessionID=projectMain(p.sessions,p.mainSessionID,managers)
      return {tasks,sessions:mainFirst(sessions,mainSessionID),...(mainSessionID?{mainSessionID}:{}),
        ...(captain?{captain}:{}),...(warnings.size?{warning:[...warnings].join(" ")}:{})}
    }

    const enrich=(snapshot:Local, hasRemoteWork:boolean)=>Effect.gen(function*(){
      const {c,config,p,status}=snapshot
      const sessionsByID=new Map(snapshot.sessionsByID), warnings=new Set(snapshot.warnings)
      const statuses=new Map<string,(id:string)=>string>([["local",status]])
      const missing=[...sessionsByID].filter(([,result])=>result.status==="missing")
      if(hasRemoteWork) {
        const resolveSession=sessionResolver(c,remoteHosts)
        yield* Effect.forEach(missing,([id,localMatch])=>resolveSession(id,localMatch).pipe(Effect.tap(result=>Effect.sync(()=>{
          sessionsByID.set(id,result)
        }))),{concurrency:6,discard:true})
      }
      if([...sessionsByID.values()].some(result=>result.status!=="known")) warnings.add("Some session titles/statuses are unavailable.")
      const remoteLocations=new Map<string,{connection:Connection;locations:Map<string,string>}>()
      for(const resolved of sessionsByID.values()) {
        if(resolved.status!=="known" || resolved.sourceID==="local") continue
        let host=remoteLocations.get(resolved.sourceID)
        if(!host) {
          host={connection:resolved.connection,locations:new Map()}
          remoteLocations.set(resolved.sourceID,host)
        }
        host.locations.set(resolved.session.id,resolved.session.location.directory)
      }
      const [resolution]=yield* Effect.all([
        "warning" in config
          ? Effect.succeed({status:"unavailable",reason:"The configured project workspace could not be verified."} as const)
          : projectCaptain(p,id=>Effect.succeed(sessionsByID.get(id) ?? {status:"unavailable"})).pipe(
            Effect.flatMap(captain=>verifyCaptainProject(p.path,captain)),
          ),
        Effect.forEach(remoteLocations,([sourceID,{connection,locations}])=>
          readLiveStatus(connection,locations,warnings).pipe(
            Effect.timeout(5500),
            Effect.tap(status=>Effect.sync(()=>{statuses.set(sourceID,status)})),
            Effect.catch(()=>Effect.sync(()=>{warnings.add("Remote live execution status is unavailable.")})),
          ),{concurrency:"unbounded",discard:true}),
      ],{concurrency:"unbounded"})
      const captain:ProjectCaptain=resolution.status==="resolved"
        ? {status:"resolved",sessionID:resolution.recipient.session.id}
        : resolution
      return projectDetail(snapshot,sessionsByID,statuses,warnings,captain)
    }).pipe(effect=>hasRemoteWork ? enrichmentSlots.withPermits(1)(effect) : effect,Effect.timeout(25_000))

    return {controller,preview,async full(onLocal?:DetailRead["onLocal"]) {
      const snapshot=await projectPromise(local,signal)
      const {root}=snapshot.config
      const hasRemoteWork=remoteHosts.length>0 && [...snapshot.sessionsByID.values()].some(result=>result.status==="missing")
      if(nativeFiles) {
        if(onLocal && hasRemoteWork) {
          signal.throwIfAborted()
          onLocal(projectDetail(snapshot,snapshot.sessionsByID,new Map([["local",snapshot.status]]),snapshot.warnings))
        }
        const [detail,workContext]=await Promise.all([
          projectPromise(enrich(snapshot,hasRemoteWork),signal),
          nativeProjectRequest(root,"consumer.context.get",{path:project.path},AbortSignal.any([signal,AbortSignal.timeout(5000)])),
        ])
        signal.throwIfAborted()
        return {...detail,workContext}
      }
      const [context,store]=await Promise.all([readWorkContext(root,project.path,signal).catch(()=>undefined),storeFor(root)])
      const withContext=(detail:ProjectDetail)=>{
        signal.throwIfAborted()
        const selected=store.all().get(project.path)
        return context || selected ? {...detail,workContext:projectWorkContext(context,selected)} : detail
      }
      if(onLocal && hasRemoteWork) {
        onLocal(withContext(projectDetail(snapshot,snapshot.sessionsByID,new Map([["local",snapshot.status]]),snapshot.warnings)))
      }
      return withContext(await projectPromise(enrich(snapshot,hasRemoteWork),signal))
    }}
  }
}
