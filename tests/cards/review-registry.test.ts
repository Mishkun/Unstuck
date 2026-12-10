import { afterEach, beforeEach, expect, test } from "bun:test"
import { mkdir, mkdtemp, rm, symlink, unlink, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { createReviewRegistry } from "../../src/review/registry"

const pid = 12345
const url = "http://localhost:43925"
const startedAt = "2026-11-26T11:11:47.054Z"
const birth = Date.parse("2026-11-26T11:11:46Z")
const alive = { startedAt: birth, command: "plannotator" }
const registryEntry = { pid, startedAt, url, port: 43925, mode: "annotate" }

let directory: string
let processes: Map<number, typeof alive | "unknown" | "gone">
let inspected: number[]
const registry = createReviewRegistry(() => directory, async candidate => {
  inspected.push(candidate)
  return processes.get(candidate) ?? "unknown"
})

beforeEach(async () => {
  directory = await mkdtemp(join(tmpdir(), "inbox-review-registry-"))
  processes = new Map([[pid, alive]])
  inspected = []
})

afterEach(async () => {
  await rm(directory, { recursive: true, force: true })
})

async function entry(overrides: Partial<typeof registryEntry & { reviewId: string }> = {}, filePid = pid) {
  await writeFile(join(directory, `${filePid}.json`), JSON.stringify({ ...registryEntry, ...overrides }))
}

test("both CLI versions bind an exact URL to a serializable review identity", async () => {
  await entry()
  const legacy = await registry.bindReview(url + "/")
  const identity = { pid, startedAt: Date.parse(startedAt), url: url + "/", processStartedAt: birth }
  expect(legacy).toEqual(identity)
  expect(await registry.reviewEnded(JSON.parse(JSON.stringify(legacy)))).toBe(false)

  await entry({ reviewId: "pn-a1b2c3" })
  const modern = await registry.bindReview(url)
  expect(modern).toEqual({ ...identity, reviewId: "pn-a1b2c3" })
})

test("same port, a different origin, or a different URL suffix does not identify a run", async () => {
  await entry()
  for (const other of [
    "https://localhost:43925",
    "http://127.0.0.1:43925",
    "http://example.test:43925",
    "http://user@localhost:43925",
    url + "/another",
    url + "/?token=other",
    url + "/#another",
    "file:///tmp/43925",
    "not a URL",
  ]) {
    expect(await registry.bindReview(other)).toBeUndefined()
  }
  expect(inspected).toEqual([])

  await entry({ url: url + "/review?token=exact" })
  expect(await registry.bindReview(url + "/review?token=wrong")).toBeUndefined()
  expect((await registry.bindReview(url + "/review?token=exact"))?.pid).toBe(pid)
})

test("a stale registry entry or an ambiguous exact match does not bind to a different review", async () => {
  await entry()
  for (const state of ["gone", "unknown", { ...alive, command: "cat" }, { ...alive, startedAt: birth + 5000 }] as const) {
    processes.set(pid, state)
    expect(await registry.bindReview(url)).toBeUndefined()
  }

  processes.set(pid, alive)
  processes.set(pid + 1, alive)
  await entry({ pid: pid + 1, reviewId: "pn-second" }, pid + 1)
  expect(await registry.bindReview(url)).toBeUndefined()
})

test("malformed, mismatched, symlinked and embedded records do not bind", async () => {
  const file = join(directory, `${pid}.json`)
  await writeFile(file, "{broken")
  expect(await registry.bindReview(url)).toBeUndefined()
  await entry({ pid: pid + 1 })
  expect(await registry.bindReview(url)).toBeUndefined()
  await entry({ startedAt: "invalid" })
  expect(await registry.bindReview(url)).toBeUndefined()

  await unlink(file)
  const embedded = join(directory, "opencode")
  await mkdir(embedded)
  const other = join(embedded, `${pid}-43925.json`)
  await writeFile(other, JSON.stringify(registryEntry))
  await symlink(other, file)
  expect(await registry.bindReview(url)).toBeUndefined()
  expect(inspected).toEqual([])
})

test("registry disappearance, read failure and unknown PID state leave a bound run open", async () => {
  await entry()
  const run = (await registry.bindReview(url))!
  expect(run).toBeDefined()
  await writeFile(join(directory, `${pid}.json`), "{broken")
  expect(await registry.reviewEnded(run)).toBe(false)
  await unlink(join(directory, `${pid}.json`))
  expect(await registry.reviewEnded(run)).toBe(false)
  processes.set(pid, "unknown")
  expect(await registry.reviewEnded(run)).toBe(false)
})

test("only exit or PID reuse can confirm an exact bound run has ended", async () => {
  await entry()
  const run = (await registry.bindReview(url))!
  expect(run).toBeDefined()

  // The port can now belong to another live Plannotator review.
  await entry({ pid: pid + 1, startedAt: "2026-11-26T11:15:00Z" }, pid + 1)
  processes.set(pid + 1, alive)
  processes.set(pid, { ...alive, startedAt: birth + 10000 })
  expect(await registry.reviewEnded(run)).toBe(true)
  processes.set(pid, "gone")
  expect(await registry.reviewEnded(run)).toBe(true)
  expect(await registry.reviewEnded({ ...run, pid: -1 })).toBe(false)
})
