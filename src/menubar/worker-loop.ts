import type { Readable, Writable } from "node:stream"

type Counts = { blockers: number; others: number }
export type CountSnapshot = { status: "ok" | "partial" | "unavailable"; counts: Counts }
export type CountsSession = {
  api: { unreadCounts(): Promise<Counts> }
  countSnapshot?(): Promise<CountSnapshot>
  warning(): string | undefined
  close(): Promise<void>
}

/** One empty line requests one result. No spontaneous output and no polling loop.
 * The owner reaps this worker after unavailable; recovery starts on the next poll.
 */
export function serveCounts(options: {
  input: Readable
  output: Writable
  open(): Promise<CountsSession>
  signal?: AbortSignal
  timeoutMs?: number
  closeTimeoutMs?: number
}): Promise<void> {
  const { input, output, signal } = options
  let session: CountsSession | undefined
  let busy = false, stopped = false
  let pollTimer: ReturnType<typeof setTimeout> | undefined
  let finish: () => void
  const done = new Promise<void>(resolve => { finish = resolve })
  const closeSession = async () => {
    const current = session
    session = undefined
    if (current) await current.close()
  }
  async function stop() {
    if (stopped) return
    stopped = true
    clearTimeout(pollTimer)
    input.pause()
    input.off("data", receive)
    input.off("end", onEnd)
    input.off("error", onEnd)
    signal?.removeEventListener("abort", onEnd)
    let timer: ReturnType<typeof setTimeout> | undefined
    try {
      await Promise.race([
        closeSession().catch(() => {}),
        new Promise<void>(resolve => { timer = setTimeout(resolve, options.closeTimeoutMs ?? 600) }),
      ])
    } finally { clearTimeout(timer); finish() }
  }
  function onEnd() { void stop() }
  function reply(value: CountSnapshot | { status: "unavailable" }) {
    return new Promise<void>((resolve, reject) => {
      output.write(JSON.stringify(value) + "\n", error => error ? reject(error) : resolve())
    })
  }
  async function poll() {
    busy = true
    try {
      const snapshot = await Promise.race([
        (async () => {
          // Explicitly yield even when a test adapter / cached operation resolves
          // synchronously; EOF and signal callbacks must always get a turn.
          await new Promise<void>(resolve => setImmediate(resolve))
          if (stopped) throw Error()
          if (!session) {
            const opened = await options.open()
            if (stopped) { await opened.close(); throw Error() }
            session = opened
          }
          const snapshot = session.countSnapshot ? await session.countSnapshot() : undefined
          const result = snapshot?.counts ?? await session.api.unreadCounts()
          if (!snapshot && session.warning()) throw Error()
          if (![result.blockers, result.others].every(n => Number.isSafeInteger(n) && n >= 0)) throw Error()
          return { status: snapshot?.status ?? "ok" as const, counts: { blockers: result.blockers, others: result.others } }
        })(),
        new Promise<never>((_, reject) => {
          // Source reads have a 12s deadline, plus bounded transport cleanup.
          // A shorter outer timeout repeatedly kills cold local discovery.
          pollTimer = setTimeout(() => reject(Error()), options.timeoutMs ?? 15000)
        }),
      ])
      if (!stopped) await reply(snapshot.status === "unavailable" ? { status: "unavailable" } : snapshot)
    } catch {
      if (!stopped) await reply({ status: "unavailable" }).catch(() => {})
      await stop()
    } finally { clearTimeout(pollTimer); busy = false }
  }
  function receive(chunk: Buffer | string) {
    // Exactly one outstanding request; reject queued polls or arbitrary input.
    // No unbounded line accumulator (including a malicious huge unterminated line).
    if (busy || Buffer.byteLength(chunk) !== 1 || chunk.toString() !== "\n") {
      void stop()
      return
    }
    void poll()
  }
  input.on("data", receive)
  input.once("end", onEnd)
  input.once("error", onEnd)
  output.on("error", onEnd)
  signal?.addEventListener("abort", onEnd, { once: true })
  if (signal?.aborted) void stop()
  return done.finally(() => { output.off("error", onEnd) })
}
