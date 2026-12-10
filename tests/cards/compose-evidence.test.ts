import { expect, test } from "bun:test"
import { mkdtemp, mkdir, readdir, rm, symlink, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { annotationMarkdown } from "../../src/review/compose"
import type { Evidence } from "../../src/inbox/cards"

test("private review keeps references in context and adds unattached captions without fetching remote inputs", async () => {
  const dir = await mkdtemp(join(tmpdir(), "compose-evidence-"))
  try {
    const out = join(dir, "private")
    await mkdir(out)
    let remoteRequests = 0
    const remote = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch() { remoteRequests++; return new Response("Unexpected request") } })
    try {
      const source = `http://127.0.0.1:${remote.port}/private.png`
      const brief = `Before\n![Referenced](evidence:1)\nAfter\n![Photo](${source})\n<img src="${source}">\n\`\`\`\n![Example](evidence:6)\n\`\`\``
      const doc = await annotationMarkdown("Question", { kind: "question", brief, evidence: [
        { kind: "mermaid", caption: "Diagram", source: "flowchart LR\nA --> B" },
        { kind: "image", caption: "Unavailable image", source },
        { kind: "video", caption: "Remote recording", source: "https://example.invalid/clip" },
      ] }, out)
      expect(doc).toContain("Before\n\nReferenced\n\n```mermaid\nflowchart LR\nA --> B\n```\n\nAfter")
      expect(doc).toContain("\\![Photo]")
      expect(doc).toContain("&lt;img")
      expect(doc).toContain("```\n![Example](evidence:6)\n```")
      expect(doc).toContain("Unavailable image — image unavailable")
      expect(doc).toContain("Remote recording — video source: ` https://example.invalid/clip `")
      expect(await readdir(out)).toEqual([])
      expect(remoteRequests).toBe(0)
    } finally { await remote.stop(true) }
  } finally { await rm(dir, { recursive: true, force: true }) }
})

test("each raster is copied once, capped at 4 MiB each and 12 MiB in total; unsupported or linked files stay private", async () => {
  const dir = await mkdtemp(join(tmpdir(), "compose-evidence-"))
  try {
    const out = join(dir, "private")
    await mkdir(out)
    const data = Buffer.alloc(4 * 1024 * 1024)
    Buffer.from("89504e470d0a1a0a", "hex").copy(data)
    const assets: Evidence[] = []
    for (let i = 0; i < 4; i++) {
      const source = join(dir, `${i}.png`)
      await writeFile(source, data)
      assets.push({ kind: "image", caption: `Image ${i}`, source })
    }
    await symlink(assets[0].source, join(dir, "linked.png"))
    await writeFile(join(dir, "oversize.png"), Buffer.concat([data, Buffer.alloc(1)]))
    for (const name of ["linked.png", "oversize.png", "unknown.svg", "missing.jpg"])
      assets.unshift({ kind: "image", caption: name, source: join(dir, name) })
    const md = await annotationMarkdown("Choose", { kind: "question", brief: "![first](evidence:5)\n![again](evidence:5)", evidence: assets }, out)
    expect((await readdir(out)).sort()).toEqual(["evidence-5.png", "evidence-6.png", "evidence-7.png"])
    expect(md.match(/evidence-5\.png/g)).toHaveLength(2)
    expect(md.match(/image unavailable/g)).toHaveLength(5)
  } finally { await rm(dir, { recursive: true, force: true }) }
})
