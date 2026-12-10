import { Database } from "bun:sqlite"
import { createHash } from "node:crypto"
import { existsSync, mkdirSync } from "node:fs"
import { homedir } from "node:os"
import { join } from "node:path"
import { z } from "zod"

export const projectPath = z.string().regex(/^(projects|\.archived)\/[^\\\0]+$/)
  .refine(path => path.split("/").every(part => part && part !== "." && part !== ".."))
export const workState = z.enum(["active", "parked", "done", "dropped"])
export type WorkState = z.infer<typeof workState>
export const workChangeInput = z.strictObject({
  path: projectPath,
  expected: workState,
  action: z.enum(["park", "resume", "settle", "drop"]),
  until: z.number().int().positive().max(8_640_000_000_000_000).optional(),
  confirmed: z.literal(true),
}).refine(value => value.action === "park" || value.until === undefined)

const line = z.strictObject({
  text: z.string().trim().min(1).max(4000),
  source: z.string().min(1).max(300),
  reason: z.string().trim().min(1).max(4000).optional(),
})
export type WorkLine = z.infer<typeof line>
export type WorkContext = {
  goal?: WorkLine; fear?: WorkLine; doneWhen?: string;
  goals: WorkLine[]; fears: WorkLine[];
}
export const contextChangeInput = z.strictObject({
  path: projectPath,
  field: z.enum(["goal", "fear"]),
  value: z.union([z.null(), z.strictObject({ custom: line.shape.text }), z.strictObject({ option: line })]),
})
type Overlays = { goal?: WorkLine | null; fear?: WorkLine | null }
export type SettlementOutcome = "done" | "not_yet" | "dropped"
type SettlementRequest = { target: string; content: string; expected: WorkState; outcome?: SettlementOutcome }
type SavedWork = Overlays & {
  state?: WorkState; until?: number; sessions?: string[]; reopened?: boolean;
  latestSettlement?: string; settlementRequests?: Record<string, SettlementRequest>;
}
export type ParkedWork = { path: string; until?: number; sessions: string[] }

export function workStatus(saved: SavedWork | undefined, pjStatus: string, now = Date.now()) {
  const baseline = pjStatus === "done" ? "done" : "active"
  const state = saved?.state ?? baseline
  if (state === "parked" && saved?.until !== undefined && saved.until <= now)
    return saved.reopened ? "active" : baseline
  return state
}

export function projectWorkContext(base: WorkContext | undefined, saved?: Overlays): WorkContext {
  const { goals = [], fears = [], doneWhen } = base ?? {}
  return {
    goals, fears, doneWhen,
    goal: saved?.goal === null ? undefined : saved?.goal ?? goals[0],
    fear: saved?.fear === null ? undefined : saved?.fear ?? fears[0],
  }
}

export function projectWorkStore(root: string, directory = process.env.INBOX_PROJECT_WORK_STATE_DIR ??
  join(process.env.XDG_STATE_HOME || join(homedir(), ".local", "state"), "opencode-async-inbox", "projects")) {
  const file = join(directory, createHash("sha256").update(root).digest("hex") + ".sqlite")
  type Row = { path: string; value: string }
  const parse = (row: Row | null): SavedWork => row ? JSON.parse(row.value) : {}
  return {
    all(): Map<string, SavedWork> {
      if (!existsSync(file)) return new Map()
      const db = new Database(file, { readonly: true })
      try {
        return new Map(db.query<Row, []>("SELECT path, value FROM work").all().map(row => [row.path, parse(row)]))
      } finally { db.close() }
    },
    update(path: string, change: (saved: SavedWork) => SavedWork | undefined): SavedWork {
      mkdirSync(directory, { recursive: true, mode: 0o700 })
      // A single SQLite transaction fences both concurrent bridges and owner
      // actions from stale views. Project notes and existing storage are untouched.
      const db = new Database(file, { create: true })
      try {
        db.exec("PRAGMA busy_timeout=1000; CREATE TABLE IF NOT EXISTS work(path TEXT PRIMARY KEY, value TEXT NOT NULL)")
        return db.transaction(() => {
          const saved = parse(db.query<Row, [string]>("SELECT path, value FROM work WHERE path = ?").get(path))
          const next = change(saved)
          if (!next) return saved
          db.run("INSERT INTO work VALUES (?, ?) ON CONFLICT(path) DO UPDATE SET value=excluded.value",
            [path, JSON.stringify(next)])
          return next
        }).immediate()
      } finally { db.close() }
    },
  }
}

export function contextLine(value: unknown, source: string): WorkLine | undefined {
  const result = line.safeParse(typeof value === "string" ? { text: value, source } :
    value && typeof value === "object" ? { text: (value as WorkLine).text, reason: (value as WorkLine).reason, source } : undefined)
  return result.success ? result.data : undefined
}
