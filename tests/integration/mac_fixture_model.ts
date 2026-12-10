// Separate process so a paused desktop run retains its loopback recipient.
import assert from "node:assert/strict"
import { appendFile, writeFile } from "node:fs/promises"
import { join } from "node:path"

export type ModelPart = { type: string; text?: string; image_url?: { url: string } }
export type ModelMessage = { role: string; content: string | ModelPart[] }

const root = process.cwd()
const server = Bun.serve({ hostname: "127.0.0.1", port: 0, async fetch(request) {
  if (new URL(request.url).pathname !== "/v1/chat/completions") return new Response(null, { status: 404 })
  const { model, messages, stream } = await request.json() as { model: string; messages: ModelMessage[]; stream: boolean }
  assert.equal(model, "fake-model")
  await appendFile(join(root, "recipient.jsonl"), JSON.stringify(messages) + "\n", { mode: 0o600 })
  const common = { id: "composer-fixture", created: 1, model }
  if (!stream) return Response.json({ ...common, object: "chat.completion", choices: [
    { index: 0, message: { role: "assistant", content: "Fixture received." }, finish_reason: "stop" },
  ] })
  const chunks = [
    { index: 0, delta: { role: "assistant", content: "Fixture received." }, finish_reason: null },
    { index: 0, delta: {}, finish_reason: "stop" },
  ].map(c => `data: ${JSON.stringify({ ...common, object: "chat.completion.chunk", choices: [c] })}\n\n`)
  return new Response(chunks.join("") + "data: [DONE]\n\n", { headers: { "content-type": "text/event-stream" } })
} })
process.on("SIGTERM", async () => {
  await server.stop()
  process.exit(0)
})
await writeFile(join(root, "model-port"), String(server.port), { mode: 0o600 })
