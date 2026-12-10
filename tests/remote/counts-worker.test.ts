import { describe, expect, test } from "bun:test"
import { PassThrough } from "node:stream"
import { serveCounts, type CountsSession, type CountSnapshot } from "../../src/menubar/worker-loop"

function fixture(options: { warning?: string; hang?: boolean; reject?: boolean; timeoutMs?: number; snapshot?: CountSnapshot; delayMs?: number } = {}) {
  const input = new PassThrough(), output = new PassThrough()
  let opened = 0, closed = 0, reads = 0, active = 0, maximum = 0
  const lines: string[] = []
  output.on("data", chunk => lines.push(chunk.toString()))
  const session: CountsSession = {
    ...(options.snapshot ? { countSnapshot: async () => options.snapshot! } : {}),
    api: { unreadCounts: async () => {
      reads++; active++; maximum = Math.max(maximum, active)
      try {
        if (options.delayMs) await new Promise(resolve => setTimeout(resolve, options.delayMs))
        if (options.hang) return await new Promise<never>(() => {})
        if (options.reject) throw Error("private diagnostic must not escape")
        return { blockers: reads, others: 2 }
      } finally { active-- }
    } },
    warning: () => options.warning,
    close: async () => { closed++ },
  }
  const controller = new AbortController()
  const done = serveCounts({ input, output, signal: controller.signal, timeoutMs: options.timeoutMs,
    open: async () => { opened++; return session } })
  const line = () => new Promise<any>(resolve => output.once("data", data => resolve(JSON.parse(data.toString()))))
  const request = async () => { const result = line(); input.write("\n"); return result }
  return { input, output, controller, done, request, lines, stats: () => ({ opened, closed, reads, maximum }) }
}

describe("persistent counts worker", () => {
  test("cold discovery exceeding the former four second deadline completes", async () => {
    const f = fixture({ delayMs: 4100 })
    expect(await f.request()).toEqual({status: "ok", counts: {blockers: 1, others: 2}})
    f.input.end(); await f.done
  }, 6000)

  test("partial zero is explicit, unavailable has no fabricated zero, worker can recover", async () => {
    for (const status of ["partial", "unavailable"] as const) {
      const f = fixture({snapshot: {status, counts: {blockers: 0, others: 0}}})
      expect(await f.request()).toEqual(status === "partial"
        ? {status, counts: {blockers: 0, others: 0}} : {status})
      await new Promise(resolve => setImmediate(resolve))
      expect(await f.request()).toEqual(status === "partial"
        ? {status, counts: {blockers: 0, others: 0}} : {status})
      f.input.end(); await f.done
      expect(f.stats().opened).toBe(1)
    }
  })
  test("opens lazily, yields while idle, reuses session across polls, and closes on EOF", async () => {
    const f = fixture()
    await new Promise(resolve => setImmediate(resolve))
    expect(f.stats().opened).toBe(0)
    expect(await f.request()).toEqual({ status: "ok", counts: { blockers: 1, others: 2 } })
    let yielded = false
    await new Promise<void>(resolve => setImmediate(() => { yielded = true; resolve() }))
    expect(yielded).toBe(true)
    expect(await f.request()).toEqual({ status: "ok", counts: { blockers: 2, others: 2 } })
    f.input.end()
    await f.done
    expect(f.stats()).toEqual({ opened: 1, closed: 1, reads: 2, maximum: 1 })
  })

  test("partial aggregation never produces successful totals", async () => {
    const f = fixture({ warning: "remote unavailable" })
    expect(await f.request()).toEqual({ status: "unavailable" })
    await f.done
    expect(f.stats().closed).toBe(1)
    expect(f.lines).toEqual(['{"status":"unavailable"}\n'])
  })

  test("request failure is sanitized, no automatic retry/restart loop", async () => {
    const f = fixture({ reject: true })
    expect(await f.request()).toEqual({ status: "unavailable" })
    await f.done
    f.input.write("\n")
    await new Promise(resolve => setImmediate(resolve))
    expect(f.stats().reads).toBe(1)
    expect(f.lines.join("")).not.toContain("private")
  })

  test("hung read times out, closes session and exits", async () => {
    const f = fixture({ hang: true, timeoutMs: 30 })
    expect(await f.request()).toEqual({ status: "unavailable" })
    await f.done
    expect(f.stats().closed).toBe(1)
  })

  test("EOF and signals during a read close promptly without late output", async () => {
    for (const signal of [false, true]) {
      const f = fixture({ hang: true })
      f.input.write("\n")
      await new Promise(resolve => setImmediate(resolve))
      if (signal) f.controller.abort()
      else f.input.end()
      await f.done
      expect(f.stats().closed).toBe(1)
      expect(f.lines).toEqual([])
    }
  })

  test("overlapping or malformed polls never queue concurrent operations", async () => {
    const f = fixture({ hang: true })
    f.input.write("\n")
    await new Promise(resolve => setImmediate(resolve))
    f.input.write("\n")
    await f.done
    expect(f.stats().maximum).toBe(1)
    expect(f.stats().reads).toBe(1)
    const malformed = fixture()
    malformed.input.write("x".repeat(8192))
    await malformed.done
    expect(malformed.stats().opened).toBe(0)
  })

  test("idle EOF never opens a service", async () => {
    const f = fixture()
    f.input.end()
    await f.done
    expect(f.stats().opened).toBe(0)
    expect(f.lines).toEqual([])
  })
})
