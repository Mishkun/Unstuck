import { expect, test } from "bun:test"
import { Effect } from "effect"
import { projectCache, projectIO, projectPromise } from "../../src/projects/io"

test("project cache shares failures but retries them immediately; successful TTL starts at completion", async () => {
  let calls = 0
  let release!: (value: number) => void
  const error = { type: "transport.unavailable" }
  const load = projectCache(projectIO(async () => {
    if (++calls === 1) throw error
    return new Promise<number>(resolve => { release = resolve })
  }), 30)
  const failures = await Promise.allSettled(Array.from({ length: 10 }, () => projectPromise(load)))
  expect(calls).toBe(1)
  for (const result of failures) {
    expect(result.status).toBe("rejected")
    if (result.status === "rejected") expect(result.reason).toBe(error)
  }
  const next = projectPromise(load)
  await Bun.sleep(50)
  release(2)
  expect(await next).toBe(2)
  expect(await projectPromise(load)).toBe(2)
  expect(calls).toBe(2)
  await Bun.sleep(50)
  const expired = projectPromise(load)
  release(3)
  expect(await expired).toBe(3)
  expect(calls).toBe(3)
})

test("deadline interrupts all parallel IO even when transports ignore abort", async () => {
  const signals: AbortSignal[] = []
  const load = Effect.forEach([1, 2, 3], () => projectIO(signal => {
    signals.push(signal)
    return new Promise<never>(() => {})
  }), { concurrency: 2 }).pipe(Effect.timeout(20))
  await expect(projectPromise(load)).rejects.toMatchObject({ _tag: "TimeoutError" })
  expect(signals).toHaveLength(2)
  expect(signals.every(signal => signal.aborted)).toBe(true)
})

test("an interrupted cached read is discarded and can be retried", async () => {
  let calls = 0
  let started!: () => void
  const ready = new Promise<void>(resolve => { started = resolve })
  const load = projectCache(projectIO(async () => {
    if (++calls === 1) {
      started()
      return new Promise<number>(() => {})
    }
    return 42
  }))
  const controller = new AbortController()
  const first = projectPromise(load, controller.signal).catch(() => "cancelled")
  await ready
  controller.abort()
  expect(await first).toBe("cancelled")
  expect(await projectPromise(load)).toBe(42)
  expect(calls).toBe(2)
})
