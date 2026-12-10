// Disposable sessions and one message of each kind on a dev instance's PRIVATE service.
// Usage (via scripts/dev-instance seed <task>): ASYNC_INBOX_SERVICE_FILE=… bun scripts/dev-instance-seed.ts <vault>
import { readFile, writeFile } from "node:fs/promises"
import { join } from "node:path"
import { Service } from "@opencode/client/service"
import { connect } from "../src/inbox/client"
import { InboxRpc } from "../src/plugin/rpc"

const file = process.env.ASYNC_INBOX_SERVICE_FILE
const vault = process.argv[2]
if (!file || !vault) throw Error("ASYNC_INBOX_SERVICE_FILE and <vault> are required")
const shared = join(process.env.HOME!, ".local/state/opencode/service.json")
if (file === shared) throw Error("refusing to seed the shared service")
const endpoint = await Service.discover({ file })
if (!endpoint) throw Error(`no private service registered at ${file}`)
const reader = await connect(vault, endpoint)
const rpc = reader.client.rpc(InboxRpc)
const options = { location: { directory: vault }, signal: AbortSignal.timeout(30000) }
// The plugin registers its RPC per location on first use; wait for it (up to 15 s).
for (let i = 0; ; i++) {
  try { await rpc.projectRoot({}, options); break }
  catch (error) {
    if ((error as { type?: string }).type !== "rpc.unavailable" || i >= 60) throw error
    await Bun.sleep(250)
  }
}

const sessions: string[] = []
for (const title of ["Dev session A", "Dev session B"]) {
  const s = await reader.client.session.create({ location: { directory: vault }, title })
  sessions.push(s.id)
}
const [a, b] = sessions
const stamp = Date.now().toString(36)
const posts = [
  { sessionID: a, requestID: `seed-question-${stamp}`, priority: "async", body: "Which layout should the reader use?",
    card: { kind: "question", brief: "Two layouts are ready.\n\n- **A** keeps the sidebar\n- **B** hides it" } },
  { sessionID: a, requestID: `seed-bundle-${stamp}`, priority: "async", body: "Which review settings should we use?",
    card: { kind: "decision", brief: "You can answer either question first.", questions: [
      { key: "theme", title: "Which theme should we review?", options: [
        { value: "light", label: "Light" }, { value: "dark", label: "Dark" },
      ] },
      { key: "notes", title: "What should the reviewer check?" },
    ] } },
  { sessionID: a, requestID: `seed-decision-${stamp}`, priority: "blocking", body: "Ship the composer change today?",
    card: { kind: "decision", brief: "The composer change passed the grid check.", recommendation: "Ship today.",
      choices: [{ label: "Ship", consequence: "Integrator releases it tonight." }, { label: "Wait", consequence: "Release moves to tomorrow." }] } },
  { sessionID: b, requestID: `seed-checklist-${stamp}`, priority: "async", body: "Please check the dev build",
    card: { kind: "checklist", brief: "Open the dev app and tick each step.", steps: [{ id: "open", label: "Open the reader" }, { id: "send", label: "Send a reply" }] } },
  { sessionID: b, requestID: `seed-info-${stamp}`, priority: "info", body: "Build passed in the dev instance" },
] as const
const published = []
for (const post of posts) published.push(await rpc.publish(post as never, options))

// Link session A to the sample project so the Projects tab has a linked session.
const readme = join(vault, "projects/dev-sample/README.md")
try {
  const text = await readFile(readme, "utf8")
  await writeFile(readme, text.replace(/opencode_sessions: \[[^\]]*\]/, `opencode_sessions: ["[${a}](raycast://script-commands/opencode-session?arguments=${a})"]`))
} catch {}

console.log(JSON.stringify({ service: endpoint.url, sessions, messages: published.map(p => (p as { messageID: string }).messageID) }))
process.exit(0)
