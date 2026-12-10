import { constants } from "node:fs"
import { open, writeFile } from "node:fs/promises"
import { extname, isAbsolute, join } from "node:path"
import { Cause, Effect, Exit } from "effect"
import type { Card, Evidence } from "../inbox/cards"
import { evidenceUnavailable } from "../media/source"

const fileIO = <A>(run: () => PromiseLike<A>) => Effect.tryPromise({ try: run, catch: error => error })

const imageLimit = 4 * 1024 * 1024
const totalLimit = 12 * 1024 * 1024

// Only evidence records create embedded resources in the exported Markdown.
// Ordinary image syntax and raw HTML in prose are retained as readable text.
const prose = (value: string) => value.replace(/</g, "&lt;").replace(/!\[/g, "\\![")
const label = (value: string) => prose(value).replace(/[\r\n]/g, " ").replace(/[[\]\\]/g, "\\$&")
const ticks = (text: string, minimum: number) => "`".repeat(Math.max(minimum, ...(text.match(/`+/g) ?? []).map(s => s.length + 1)))

function copyImage(source: string, directory: string, index: number, budget: number) {
  return Effect.scoped(Effect.gen(function*() {
    const ext = extname(source).toLowerCase()
    if (!isAbsolute(source) || source.split("/").some(part => part.startsWith(".")) ||
       ![".png", ".jpg", ".jpeg", ".webp"].includes(ext)) return
    const handle = yield* Effect.acquireRelease(
      fileIO(() => open(source, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK)),
      handle => fileIO(() => handle.close()).pipe(Effect.orDie),
    )
    const info = yield* fileIO(() => handle.stat())
    if (!info.isFile() || info.size < 12 || info.size > Math.min(imageLimit, budget)) return
    // Bound the read even if the source grows between stat and read.
    const bytes = Buffer.alloc(info.size)
    if ((yield* fileIO(() => handle.read(bytes, 0, info.size, 0))).bytesRead !== info.size) return
    const valid = ext === ".png" ? bytes.subarray(0, 8).equals(Buffer.from("89504e470d0a1a0a", "hex")) :
      ext === ".webp" ? bytes.toString("ascii", 0, 4) === "RIFF" && bytes.toString("ascii", 8, 12) === "WEBP" :
      bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff
    if (!valid) return
    const filename = `evidence-${index}${ext}`
    yield* fileIO(() => writeFile(join(directory, filename), bytes, { mode: 0o600 }))
    return { filename, size: bytes.length }
  }).pipe(Effect.uninterruptible))
}

export async function annotationMarkdown(body: string, card: Card, directory: string) {
  const result = await Effect.runPromiseExit(markdown(body, card, directory))
  if (Exit.isFailure(result)) throw Cause.squash(result.cause)
  return result.value
}

function markdown(body: string, card: Card, directory: string) {
  return Effect.gen(function*() {
    const evidence = card.evidence ?? []
    const used = new Set<number>()
    const copies = new Map<number, string | undefined>()
    let budget = totalLimit
    function attachment(item: Evidence | undefined, index: number, caption: string) {
      return Effect.gen(function*() {
        used.add(index)
        const title = label(caption || item?.caption || `Evidence ${index}`)
        if (!item) return `${title} — evidence ${index} is not attached.`
        const unavailable = evidenceUnavailable(item.source)
        if (unavailable) return `${title} — ${prose(unavailable)}`
        if (item.kind === "mermaid") {
          const fence = ticks(item.source, 3)
          return `${title}\n\n${fence}mermaid\n${item.source}\n${fence}`
        }
        if (item.kind === "video") {
          const fence = ticks(item.source, 1)
          return `${title} — video source: ${fence} ${item.source.replace(/[\r\n]/g, " ")} ${fence}`
        }
        if (!copies.has(index)) {
          const file = yield* copyImage(item.source, directory, index, budget).pipe(Effect.catch(() => Effect.succeed(undefined)))
          copies.set(index, file?.filename)
          budget -= file?.size ?? 0
        }
        const file = copies.get(index)
        return file ? `${title}\n\n![${title}](${file})` : `${title} — image unavailable for this private review.`
      })
    }
    const lines = [`# ${prose(body)}`, ""]
    let fence: string | undefined
    for (const line of (card.brief ?? "").split(/\r?\n/)) {
      const delimiter = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(line)
      if (fence || delimiter || /^( {4}|\t)/.test(line)) {
        if (!fence && delimiter) fence = delimiter[1]
        else if (fence && delimiter?.[1].startsWith(fence) && !delimiter[2].trim()) fence = undefined
        lines.push(line)
        continue
      }
      const ref = /^ {0,3}!\[((?:\\.|[^\]\\])*)\]\(evidence:(\d+)\)[ \t]*$/.exec(line)
      if (ref) lines.push("", yield* attachment(evidence[Number(ref[2]) - 1], Number(ref[2]), ref[1]), "")
      else lines.push(prose(line))
    }
    for (const [i, item] of evidence.entries()) {
      if (!used.has(i + 1)) lines.push("", yield* attachment(item, i + 1, item.caption))
    }
    if (card.kind === "decision" && "recommendation" in card) lines.push("", "## Recommendation", "", prose(card.recommendation),
      "", "## Choices", "", ...card.choices.map(c => `- **${label(c.label)}** — ${prose(c.consequence)}`))
    return lines.join("\n") + "\n"
  })
}
