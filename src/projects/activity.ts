import { execFile } from "node:child_process"
import { constants } from "node:fs"
import { promisify } from "node:util"
import { open, realpath } from "node:fs/promises"
import { dirname, isAbsolute, resolve } from "node:path"
import { contextLine, projectPath, type WorkContext } from "./work"

export type ProjectActivityData=Map<string,number> & {titles?:Map<string,string>}
export type ProjectActivity = (root:string,paths:string[],signal:AbortSignal)=>Promise<ProjectActivityData>
const run=promisify(execFile)
/** Bounded, batched commit evidence; passive application views never change it. */
export function parseActivity(log:string,paths:string[]) {
  const result=new Map<string,number>()
  const ordered=[...paths].sort((a,b)=>b.length-a.length)
  let at=0
  for(const line of log.split("\n")) {
    if(/^@\d+$/.test(line)) { at=Number(line.slice(1))*1000; continue }
    if(!at) continue
    const owner=ordered.find(path=>line.startsWith(path+"/"))
    if(owner) result.set(owner,Math.max(result.get(owner)??0,at))
  }
  return result
}
const contextLabels = {
  goal: "goal|цель",
  fear: "fear|страх|опасение",
  doneWhen: "done when|completion criteri(?:on|a)|definition of done|критери(?:й|и) (?:готовности|завершения|выполнения)|готово,? когда",
}
type ContextField = keyof typeof contextLabels
const contextFields = (Object.keys(contextLabels) as ContextField[]).map(field => {
  const label = `(?:${contextLabels[field]})`
  return {
    field,
    plain: new RegExp(`^${label}(?:[.:]$|[ \\t]*(?::|[—–])([ \\t]*.*)|$)`, "iu"),
    bold: new RegExp(`^(\\*\\*|__)${label}[.:]?\\1(?:[ \\t]*[.:—–])?[ \\t]*(.*)$`, "iu"),
  }
})
const openingFence = /^ {0,3}(~{3,}|`{3,}(?=[^`]*$))/

/** Match labels in visible Markdown, keeping headings and list indentation as field boundaries. */
function workSections(body: string): Partial<Record<ContextField, string>> {
  let fence: string | undefined
  let inComment = false
  let listIndent: number | undefined
  const lines = body.split(/\r?\n/).map(raw => {
    if (fence) {
      const end = /^ {0,3}(`{3,}|~{3,})[ \t]*$/.exec(raw)?.[1]
      if (end?.[0] === fence[0] && end.length >= fence.length) fence = undefined
      return { line: "", boundary: true }
    }
    if (!inComment) {
      fence = openingFence.exec(raw)?.[1]
      if (fence) return { line: "", boundary: true }
    }
    let line = ""
    let cursor = 0
    while (cursor < raw.length) {
      const token = inComment ? "-->" : "<!--"
      const offset = raw.indexOf(token, cursor)
      if (!inComment) line += raw.slice(cursor, offset === -1 ? undefined : offset)
      if (offset === -1) break
      inComment = !inComment
      cursor = offset + token.length
    }
    fence = openingFence.exec(line)?.[1]
    if (fence) return { line: "", boundary: true }
    const heading = /^ {0,3}(#{1,6})[ \t]+(.*)$/.exec(line)
    const marker = /^( *)(?:[-*+]|\d{1,9}[.)])[ \t]+/.exec(line)
    const nested = listIndent !== undefined && line.startsWith(" ".repeat(listIndent))
    if (!nested && line.trim()) listIndent = marker?.[0].length
    const text = heading?.[2]?.replace(/[ \t]+#+[ \t]*$/, "") ??
      (marker ? line.slice(marker[0].length) : line.trimStart())
    const label = nested || /^ {4}|^\t/.test(line) ? undefined : contextFields.find(({ plain, bold }) =>
      plain.test(text.trimEnd()) || bold.test(text.trimEnd()))
    const content = label && (label.bold.exec(text.trimEnd())?.[2] ?? label.plain.exec(text.trimEnd())?.[1] ?? "")
    return { line, heading: heading?.[1]?.length, marker, field: label?.field, content, boundary: false }
  })

  const result: Partial<Record<ContextField, string>> = {}
  for (const [index, entry] of lines.entries()) {
    if (!entry.field || result[entry.field]) continue
    const parts = [entry.content ?? ""]
    for (let nextIndex = index + 1; nextIndex < lines.length; nextIndex++) {
      const next = lines[nextIndex]!
      if (next.boundary || next.field) break
      if (entry.heading && !entry.content) {
        if (next.heading && next.heading <= entry.heading) break
        parts.push(next.line)
      } else if (entry.marker) {
        const indent = entry.marker[0].length
        if (next.line.trim() && !next.line.startsWith(" ".repeat(indent))) break
        parts.push(next.line.slice(indent))
      } else {
        if (!next.line.trim() || next.heading || next.marker) break
        parts.push(next.line)
      }
    }
    const value = parts.join("\n").trim()
    if (value) result[entry.field] = value
  }
  return result
}

const contextNoteLimit = 128 * 1024

/** The project note owns its goal and Done when. Area risks are explicit note context. */
export async function readWorkContext(root: string, path: string, signal: AbortSignal): Promise<WorkContext | undefined> {
  if (!projectPath.safeParse(path).success) return
  const vault = await realpath(root)
  async function readNote(relative: string) {
    signal.throwIfAborted()
    const file = await boundedNote(vault, relative)
    if (!file) return
    try {
      // Unlike catalog headings, written context can follow a long project log.
      const buffer = Buffer.alloc(contextNoteLimit + 1)
      const { bytesRead } = await file.read(buffer, 0, buffer.length, 0)
      const end = bytesRead > contextNoteLimit ? buffer.lastIndexOf(0x0a, contextNoteLimit - 1) + 1 : bytesRead
      const markdown = buffer.toString("utf8", 0, end).replace(/^\uFEFF/, "")
      const header = /^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/.exec(markdown)
      let meta: Record<string, unknown> = {}
      if (header) try {
        const value = Bun.YAML.parse(header[1]!)
        if (value && typeof value === "object") meta = value as typeof meta
      } catch { /* Markdown sections remain readable with a malformed header. */ }
      return { meta, sections: workSections(markdown.slice(header?.[0].length ?? 0)) }
    } finally { await file.close() }
  }
  const note = await readNote(`${path}/README.md`)
  if (!note) return
  const options = (values: unknown[], source: string) => values.flatMap(value =>
    (Array.isArray(value) ? value : [value]).flatMap(value => contextLine(value, source) ?? []))
  const goals = options([note.meta.goal, note.sections.goal, note.meta.goals], "project")
  const projectFears = options([note.meta.fear, note.sections.fear, note.meta.fears, note.meta.risks], "project")
  const areaLinks = Array.isArray(note.meta.areas) ? note.meta.areas : []
  const areaFears = await Promise.all(areaLinks.slice(0, 12).map(async (link: unknown) => {
    if (typeof link !== "string") return []
    const match = /^\[\[(20_Areas\/[a-zA-Z0-9_/-]+?)(?:\.md)?(?:\|([^\]]+))?\]\]$/.exec(link)
    if (!match) return []
    const area = await readNote(`${match[1]}.md`)
    if (!area) return []
    const title = match[2] ?? [area.meta.title, area.meta.name]
      .find((value): value is string => typeof value === "string" && value.trim().length > 0)
      ?? match[1]!.split("/").filter(part => part !== "SKILL").at(-1)?.replace(/^area-/, "").replace(/-/g, " ")
    return options([area.meta.fear, area.sections.fear, area.meta.fears, area.meta.risks], `area · ${title}`)
  }))
  const doneWhen = [note.meta.doneWhen, note.meta.done_when, note.sections.doneWhen]
    .find((value): value is string => typeof value === "string" && value.trim().length > 0)
  const fears = [...areaFears.flat(), ...projectFears]
  if (goals.length || fears.length || doneWhen) return { goals, fears, doneWhen }
}

async function boundedNote(vault: string, relative: string) {
  const note = resolve(vault, relative)
  if (!note.startsWith(vault + "/") || resolve(vault, relative) !== `${vault}/${relative}`) return
  let file
  try {
    if (await realpath(note) !== note) return
    file = await open(note, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK)
    if ((await file.stat()).isFile() && await realpath(note) === note) return file
  } catch { /* A missing note supplies no options. */ }
  await file?.close().catch(() => {})
}
export const readProjectActivity:ProjectActivity=async(root,paths,signal)=>{
  let result:ProjectActivityData=new Map<string,number>()
  try {
    const {stdout}=await run("git",["log","-1000","--format=@%ct","--name-only","--no-renames","--","projects/"],{cwd:root,signal,timeout:5000,maxBuffer:4*1024*1024})
    result=parseActivity(stdout,paths)
  } catch { /* Non-git vaults still have creation/edit evidence from their note. */ }
  const headers=await readProjectHeaders(root,paths,signal)
  for(const [path,mtime] of headers) result.set(path,Math.max(result.get(path)??0,mtime))
  result.titles=headers.titles
  return result
}

/** Read metadata and at most 32 KiB from each requested project note. */
export async function readProjectHeaders(root:string,paths:readonly string[],signal:AbortSignal):Promise<ProjectActivityData & {titles:Map<string,string>}> {
  const result=Object.assign(new Map<string,number>(),{titles:new Map<string,string>()})
  signal.throwIfAborted()
  if(!root || !paths.length) return result
  const vault=await realpath(root).catch(()=>undefined)
  if(!vault || dirname(vault)===vault) return result
  const requested=[...new Set(paths)]
  for(let offset=0;offset<requested.length;offset+=8) {
    signal.throwIfAborted()
    await Promise.all(requested.slice(offset,offset+8).map(async path=>{
      if(isAbsolute(path) || !/^(projects|\.archived)\/[^\\\0]+$/.test(path)
        || path.split("/").some(part=>!part || part===".." || part===".")) return
      const directory=resolve(vault,path)
      const note=resolve(directory,"README.md")
      let file
      try {
        // The literal directory and note must resolve to themselves beneath
        // the canonical vault. O_NOFOLLOW also fences a replaced final link.
        if(await realpath(directory)!==directory || await realpath(note)!==note) return
        file=await open(note,constants.O_RDONLY|constants.O_NOFOLLOW|constants.O_NONBLOCK)
        const info=await file.stat()
        if(!info.isFile()) return
        if(await realpath(note)!==note) return
        result.set(path,info.mtimeMs)
        const buffer=Buffer.alloc(32768)
        const {bytesRead}=await file.read(buffer,0,buffer.length,0)
        const header=/^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/.exec(buffer.toString("utf8",0,bytesRead))?.[1]
        if(header) {
          const value=Bun.YAML.parse(header) as {title?:unknown}
          if(typeof value?.title==="string" && value.title.trim()) result.titles.set(path,value.title.trim())
        }
      } catch {} finally { await file?.close().catch(()=>{}) }
    }))
  }
  signal.throwIfAborted()
  return result
}
