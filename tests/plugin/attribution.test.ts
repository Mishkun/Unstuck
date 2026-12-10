import { expect, test } from "bun:test"
import { mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { makeProjectLookup } from "../../src/plugin/adapters"
import { readProjectHeaders } from "../../src/projects/activity"

const envelope = (projects: unknown[]) => ({version:1,ok:true,data:{projects}})

test("batch attribution uses one catalog with archived membership and bounded native reads", async () => {
  const reads: string[][] = []
  let active = 0, peak = 0
  const lookup = makeProjectLookup(async id => {
    peak = Math.max(peak, ++active)
    await Bun.sleep(2)
    active--
    if (id === "ses_missing") throw {_tag:"Session.NotFoundError"}
    return {title:`title ${id}`}
  }, async args => {
    reads.push(args)
    return envelope([
      {path:"projects/a",name:"A",sessions:[{id:"ses_0"},{id:"ses_0"}]},
      {path:".archived/b",name:"B",sessions:[{id:"ses_0"},{id:"ses_missing"}]},
    ])
  })
  const result = await lookup.batch!([...Array.from({length:15}, (_,i) => `ses_${i}`), "ses_missing", "ses_0"])
  expect(reads).toEqual([["list","--archived","--fields","path,name,sessions","--json"]])
  expect(result.size).toBe(16)
  expect(result.get("ses_0")?.projects.map(p => p.path)).toEqual(["projects/a",".archived/b"])
  expect(result.get("ses_missing")?.sessionStatus).toBe("missing")
  expect(result.get("ses_1")?.projects).toEqual([])
  expect(peak).toBe(6)
})

test("catalog failures stay unavailable, and a later batch reads fresh membership", async () => {
  let value: unknown = envelope([{path:"projects/a",name:"A"}])
  const lookup = makeProjectLookup(async () => { throw Error("offline") }, async () => value)
  expect((await lookup.batch!(["ses_a"])).get("ses_a")).toEqual({
    title:"ses_a",sessionStatus:"unavailable",projectStatus:"unavailable",projects:[],
  })
  value = envelope([{path:"projects/a",name:"A",sessions:[{id:"ses_a"}]}])
  expect((await lookup.batch!(["ses_a"])).get("ses_a")?.projects).toEqual([{path:"projects/a",name:"A"}])
})

test("single-owner lookup retains scoped command and empty batches do not read", async () => {
  const reads: string[][] = []
  const lookup = makeProjectLookup(async () => ({}), async args => {
    reads.push(args); return envelope([{path:"projects/a",name:"A"}])
  })
  expect(await lookup.batch!([])).toEqual(new Map())
  expect((await lookup("ses_a")).projectStatus).toBe("ok")
  expect(reads).toEqual([["list","--session","ses_a","--archived","--json"]])
})

test("both attribution scopes read only matching project notes and fall back to their catalog name", async () => {
  const root = await mkdtemp(join(tmpdir(),"inbox-owner-projects-"))
  try {
    await mkdir(join(root,"projects/a"),{recursive:true})
    await mkdir(join(root,".archived/b"),{recursive:true})
    await writeFile(join(root,"projects/a/README.md"),'---\ntitle: "Owner-host project title"\n---\n')
    const catalog = [
      {path:"projects/a",name:"slug-a",sessions:[{id:"ses_a"},{id:"ses_b"}]},
      {path:".archived/b",name:"archived-b",sessions:[{id:"ses_a"}]},
      {path:"projects/unmatched",name:"Other",sessions:[{id:"ses_other"}]},
    ]
    const pathsRead:string[][] = []
    const lookup = makeProjectLookup(async () => ({title:"Session title"}), async args =>
      envelope(args.includes("--session") ? catalog.slice(0,2) : catalog), (paths,signal) => {
      pathsRead.push(paths)
      return readProjectHeaders(root,paths,signal)
    })
    const expected = [
      {path:"projects/a",name:"Owner-host project title"},
      {path:".archived/b",name:"archived-b"},
    ]
    expect(await lookup("ses_a")).toMatchObject({title:"Session title",projectStatus:"ok",projects:expected})
    const owners = await lookup.batch!(["ses_a","ses_b","ses_unlinked"])
    expect(owners.get("ses_a")?.projects).toEqual(expected)
    expect(owners.get("ses_b")?.projects).toEqual(expected.slice(0,1))
    expect(owners.get("ses_unlinked")?.projects).toEqual([])
    expect(pathsRead).toEqual([["projects/a",".archived/b"],["projects/a",".archived/b"]])
  } finally { await rm(root,{recursive:true,force:true}) }
})

test("the header reader blocks traversal and symlinks, preserves mtime, and bounds reads", async () => {
  const parent = await mkdtemp(join(tmpdir(),"inbox-project-headers-"))
  const root = join(parent,"vault"), outside = join(parent,"outside")
  try {
    await Promise.all([".archived/valid","projects/link-note","projects/oversize"].map(p => mkdir(join(root,p),{recursive:true})))
    await mkdir(outside)
    await writeFile(join(outside,"README.md"),"---\ntitle: Outside\n---\n")
    await symlink(outside,join(root,"projects/link-directory"))
    await symlink(join(outside,"README.md"),join(root,"projects/link-note/README.md"))
    await writeFile(join(root,".archived/valid/README.md"),"---\ntitle: Archived title\n---\n")
    await writeFile(join(root,"projects/oversize/README.md"),`---\n# ${"a".repeat(33_000)}\ntitle: Beyond boundary\n---\n`)
    const headers = await readProjectHeaders(root,[
      outside,"../outside","projects/../../outside","projects/link-directory","projects/link-note",
      ".archived/valid","projects/oversize",
    ],new AbortController().signal)
    expect([...headers.keys()].sort()).toEqual([".archived/valid","projects/oversize"])
    expect(headers.get(".archived/valid")).toBeGreaterThan(0)
    expect([...headers.titles]).toEqual([[".archived/valid","Archived title"]])
    await expect(readProjectHeaders(root,[".archived/valid"],AbortSignal.abort())).rejects.toThrow()
  } finally { await rm(parent,{recursive:true,force:true}) }
})
