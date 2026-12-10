import { execFile } from "node:child_process"
import { realpath, stat } from "node:fs/promises"
import { homedir } from "node:os"
import { basename, isAbsolute, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { promisify } from "node:util"
import { parseIdentity } from "../federation/aggregate"
import type { Row } from "../inbox/model"

export type FileLink = { href: string; label: string; start: number; end: number }
export class FileLinkError extends Error {}

const documentName = /\.(pdf|md|markdown|txt|csv|docx?|pptx?|xlsx?|od[pst]|key|numbers|pages|png|jpe?g|webp|html?)$/i
const control = /[\x00-\x1f\x7f]/
const rooted = /^(?:\/(?!\/)|~\/|\.\.?\/|file:\/\/)/i

function documentPath(href: string, literal = false) {
  if (!href || control.test(href) || href.startsWith("//")) return
  let path: string
  try {
    if (/^file:\/\//i.test(href)) path = fileURLToPath(href)
    else {
      if (/^[a-z][a-z0-9+.-]*:/i.test(href)) return
      const name = literal && documentName.test(href) ? href : href.split("#", 1)[0]!
      path = literal ? name : decodeURIComponent(name.replace(/%(?![0-9a-f]{2})/gi, "%25"))
    }
  } catch { return }
  if (documentName.test(path) && !control.test(path) && !path.startsWith("//")) return path
}

/** Source offsets let renderers retain all surrounding prose and punctuation. */
export function fileLinks(text: string): FileLink[] {
  const links: FileLink[] = []
  let offset = 0, fence = ""
  for (const line of text.split("\n")) {
    const start = offset
    offset += line.length + 1
    const marker = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(line)
    if (marker && !fence) { fence = marker[1]!; continue }
    if (fence) {
      if (marker && marker[1]![0] === fence[0] && marker[1]!.length >= fence.length && !marker[2]!.trim()) fence = ""
      continue
    }
    if (/^(?: {4}|\t)/.test(line)) continue
    // Consume entire inline-code spans and Markdown links, even when they are
    // not documents, so paths inside shell snippets or web URLs stay untouched.
    const tokens = /(`+)([^`]+?)\1|(!?)\[([^\]\n]*)\]\(\s*(?:<([^>\n]+)>|((?:\\.|[^()\s\\]|\([^()\n]*\))+))(?:[ \t]+(?:"[^"\n]*"|'[^'\n]*'|\([^()\n]*\)))?\s*\)|(?<![^\s(])((?:file:\/\/|~\/|\.\.?\/|\/(?!\/))[^\s`<>"']+)/gi
    for (const match of line.matchAll(tokens)) {
      const literal = match[2], explicit = match[4] !== undefined
      if (match[3] === "!") continue
      const href = literal ?? (explicit ? (match[5] ?? match[6])!.replace(/\\([()\\])/g, "$1") : match[7]!.replace(/[.,;:!?)]+$/, ""))
      if (!explicit && !rooted.test(href)) continue
      const path = documentPath(href, !explicit)
      if (!path) continue
      const pos = start + match.index
      links.push({href, label: explicit && match[4] ? match[4] : basename(path), start: pos,
        end: pos + (match[7] ? href.length : match[0].length)})
    }
  }
  return links
}

type MessageFileRow = Pick<Row, "sessionID" | "messageID" | "body" | "card">
type FileIO = {
  directory(sessionID: string): Promise<string>
  open(path: string): Promise<unknown>
}
const defaultIO: FileIO = {
  async directory(sessionID) {
    const { connect } = await import("../inbox/client")
    const { client } = await connect()
    return (await client.session.get({sessionID}, {signal: AbortSignal.timeout(5000)})).location.directory
  },
  async open(path) { await promisify(execFile)("/usr/bin/open", [path], {timeout: 10000}) },
}

function localID(value: string, kind: "message" | "session") {
  if (!value.startsWith("[")) return value
  const { host, id } = parseIdentity(value, kind)
  if (host !== "local") throw new FileLinkError("This file is on the other host. Open it in that host’s Inbox.")
  return id
}

export async function openMessageFile(row: MessageFileRow, href: string, io: FileIO = defaultIO) {
  localID(row.messageID, "message")
  const sessionID = localID(row.sessionID, "session")
  const fields = [row.body, row.card?.brief ?? "", row.card?.kind === "decision" && "recommendation" in row.card ? row.card.recommendation : ""]
  const links = fields.flatMap(text => fileLinks(text).map(link => ({
    href: link.href, path: documentPath(link.href, text[link.start] !== "["),
  })))
  const requested = documentPath(href)
  let path = (links.find(link => link.href === href) ?? links.find(link => link.path === requested))?.path
  if (!path) throw new FileLinkError("This document is no longer linked in the message.")
  if (path.startsWith("~/")) path = resolve(homedir(), path.slice(2))
  else if (!isAbsolute(path)) {
    const directory = await io.directory(sessionID).catch(() => undefined)
    if (!directory || !isAbsolute(directory)) throw new FileLinkError("The session’s working directory is unavailable.")
    path = resolve(directory, path)
  }
  const file = await realpath(path).catch(() => undefined)
  if (!file || !documentName.test(file) || !(await stat(file).catch(() => undefined))?.isFile())
    throw new FileLinkError(`Document not found or unsupported: ${basename(path)}`)
  await io.open(file).catch(() => { throw new FileLinkError(`Could not open ${basename(file)}.`) })
}
