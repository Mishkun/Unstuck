import { execFile } from "node:child_process"
import { constants, existsSync } from "node:fs"
import { open, readdir } from "node:fs/promises"
import { homedir } from "node:os"
import { basename, isAbsolute, join, resolve } from "node:path"
import { promisify } from "node:util"

type RegistryEntry = {
  url: string
  pid: number
  startedAt: number
  reviewId?: string
}

/** Serializable identity of a review on the inbox owner's machine. Times are epoch milliseconds. */
export type ReviewRun = RegistryEntry & {
  processStartedAt: number
}

type ProcessState = "gone" | "unknown" | { startedAt: number; command: string }
type InspectProcess = (pid: number) => Promise<ProcessState>

const ps = promisify(execFile)
const entrySizeLimit = 64 * 1024
const validPid = (pid: unknown): pid is number =>
  typeof pid === "number" && Number.isInteger(pid) && pid > 0 && pid <= 0x7fff_ffff

function sessionsDirectory() {
  const home = homedir()
  const override = process.env.PLANNOTATOR_DATA_DIR?.trim()
  if (override) {
    const data = override === "~" ? home : /^~[/\\]/.test(override) ? join(home, override.slice(2)) : resolve(override)
    return join(data, "sessions")
  }
  const legacy = join(home, ".plannotator")
  const xdg = process.env.XDG_DATA_HOME?.trim()
  if (!xdg || !isAbsolute(xdg)) return join(legacy, "sessions")
  const data = join(xdg, "plannotator")
  const hasData = (directory: string) => ["history", "sessions", "drafts", "inbox", "claude-code-mod", "install-flags.json"]
    .some(marker => existsSync(join(directory, marker)))
  // Both CLI versions prefer an existing legacy directory unless it is stray.
  return join(!existsSync(legacy) || (hasData(data) && !hasData(legacy)) ? data : legacy, "sessions")
}

function canonicalUrl(value: string) {
  const url = URL.parse(value)
  if (url && ["http:", "https:"].includes(url.protocol) && !url.username && !url.password) return url.href
}

async function readEntry(directory: string, pid: number): Promise<RegistryEntry | undefined> {
  try {
    const file = await open(join(directory, `${pid}.json`), constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK)
    try {
      if (!(await file.stat()).isFile()) return
      const buffer = Buffer.alloc(entrySizeLimit + 1)
      const { bytesRead } = await file.read(buffer)
      if (bytesRead > entrySizeLimit) return
      const data = JSON.parse(buffer.toString("utf8", 0, bytesRead))
      if (data?.pid !== pid || data.host !== undefined || typeof data.url !== "string" ||
          typeof data.startedAt !== "string" || (data.reviewId !== undefined && typeof data.reviewId !== "string")) return
      const url = canonicalUrl(data.url)
      const startedAt = Date.parse(data.startedAt)
      if (url && Number.isFinite(startedAt)) return { pid, startedAt, url, ...(data.reviewId ? { reviewId: data.reviewId } : {}) }
    } finally {
      await file.close()
    }
  } catch {
    // Discovery is best effort. A missing, unreadable or malformed file cannot bind a run.
  }
}

async function inspectProcess(pid: number): Promise<ProcessState> {
  if (process.platform !== "darwin") return "unknown"
  try {
    process.kill(pid, 0)
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "ESRCH" ? "gone" : "unknown"
  }
  try {
    const { stdout } = await ps("/bin/ps", ["-p", String(pid), "-o", "lstart=", "-o", "comm="], {
      env: { LC_ALL: "C", TZ: "UTC" }, timeout: 1000, maxBuffer: 4096,
    })
    const fields = stdout.trim().match(/^(\w{3}\s+\w{3}\s+\d{1,2}\s+\d{2}:\d{2}:\d{2}\s+\d{4})[ \t]+([^\r\n]+)$/)
    if (fields) {
      const startedAt = Date.parse(`${fields[1]} UTC`)
      if (Number.isFinite(startedAt)) return { startedAt, command: basename(fields[2]) }
    }
  } catch {
    // ps can fail for reasons other than the process exiting.
  }
  return "unknown"
}

export function createReviewRegistry(directory: () => string, inspect: InspectProcess = inspectProcess) {
  return {
    async bindReview(url: string): Promise<ReviewRun | undefined> {
      const exact = canonicalUrl(url)
      if (!exact) return
      const path = directory()
      // Only top-level CLI entries have one dedicated process per review.
      const files = await readdir(path).catch(() => [])
      let run: ReviewRun | undefined
      for (const file of files) {
        const pid = Number(file.slice(0, -5))
        if (!validPid(pid) || file !== `${pid}.json`) continue
        const entry = await readEntry(path, pid)
        if (!entry || entry.url !== exact) continue
        const state = await inspect(pid)
        if (state === "gone") continue
        if (state === "unknown") return
        // A stale record can outlive its PID. Its process must predate the registration.
        if (state.command !== "plannotator" || state.startedAt > entry.startedAt) continue
        const current = await readEntry(path, pid)
        if (current?.url !== exact || current.startedAt !== entry.startedAt || current.reviewId !== entry.reviewId || run) return
        run = { ...entry, processStartedAt: state.startedAt }
      }
      return run
    },
    async reviewEnded(run: ReviewRun): Promise<boolean> {
      if (!validPid(run.pid) || !Number.isFinite(run.processStartedAt) || !Number.isFinite(run.startedAt)) return false
      const state = await inspect(run.pid)
      // The registry can disappear independently of the review. Only positive
      // OS evidence (missing PID or a different process birth) confirms its end.
      return state === "gone" || (state !== "unknown" && state.startedAt !== run.processStartedAt)
    },
  }
}

export const { bindReview, reviewEnded } = createReviewRegistry(sessionsDirectory)
