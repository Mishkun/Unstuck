import { expect, test } from "bun:test"
import { mkdtemp, writeFile, rm, symlink } from "node:fs/promises"
import { join } from "node:path"
import { tmpdir } from "node:os"
import { Inbox } from "../../src/inbox/application"
import { Replies } from "../../src/replies/service"
import { imageBytes, imageFiles, validateImages, type ReplyImage } from "../../src/replies/images"
import type { Delivery, MessageRecord } from "../../src/inbox/model"
import { importReplyImages } from "../../integrations/rune/bridge"
import { replyPreview } from "../../src/inbox/model"

export const tiny: ReplyImage = { name: "fixture.png", mime: "image/png",
  data: "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEklEQVR4nGP4z8DAAMIM/4EAAB/uBfsL2WiLAAAAAElFTkSuQmCC" }

test("private images survive restore; removed images never deliver; attachment-only send is recoverable and idempotent", async () => {
  const records = new Map<string, MessageRecord>(), deliveries: Delivery[] = []
  const inbox = new Inbox({
    async get(id) { return structuredClone(records.get(id)) },
    async set(record) { records.set(record.messageID, structuredClone(record)) },
    async *all() { for (const record of records.values()) yield structuredClone(record) },
  }, async title => ({ title, sessionStatus: "known", projectStatus: "ok", projects: [] }))
  const replies = new Replies(inbox, async delivery => { deliveries.push(delivery); return "admitted" })
  const { messageID } = await inbox.publish("owner", { requestID: "post", priority: "async", body: "Image fixture" })
  const draft = { kind: "answer" as const, text: "", requestID: "image", images: [tiny, {...tiny, name: "removed.png"}] }
  await replies.save(messageID, "user", draft)
  expect((await replies.draft(messageID, "user"))?.images).toEqual(draft.images)
  expect(await replies.draft(messageID, "another")).toBeNull()
  expect(JSON.stringify(await inbox.history(messageID))).not.toContain(tiny.data)
  draft.images.pop()
  await replies.save(messageID, "user", draft)
  const saved = await replies.submit(messageID, "user", draft, AbortSignal.abort())
  expect(saved.status).toBe("pending")
  expect(deliveries).toHaveLength(0)
  expect(await replies.draft(messageID, "user")).toBeNull()
  await replies.recover(new AbortController().signal)
  expect(deliveries).toHaveLength(1)
  expect(deliveries[0]).toMatchObject({ endpoint: "prompt", images: [tiny], delivery: "queue" })
  expect(imageFiles(deliveries[0]!.images!)[0]!.uri).toBe(`data:image/png;base64,${tiny.data}`)
  await replies.submit(messageID, "user", draft, new AbortController().signal)
  expect(deliveries).toHaveLength(1)
  await expect(replies.submit(messageID, "user", { ...draft, images: [] }, AbortSignal.abort())).rejects.toThrow("different content")
  expect(JSON.stringify(await inbox.history(messageID))).not.toContain("removed.png")
  expect(JSON.stringify(await inbox.history(messageID))).not.toContain(tiny.data)
  expect(JSON.stringify(await inbox.history(messageID))).toContain("fixture.png")
  await replies.submit(messageID, "user", { ...draft, kind: "followup", requestID: "next" }, new AbortController().signal)
  expect(deliveries).toHaveLength(2)
})

test("image validation bounds count, total size, canonical bytes, filename and type", () => {
  expect(imageBytes(tiny).length).toBeGreaterThan(24)
  expect(() => validateImages(Array(5).fill(tiny))).toThrow()
  expect(() => imageBytes({ ...tiny, data: tiny.data + "\n" })).toThrow()
  expect(() => imageBytes({ ...tiny, mime: "image/jpeg" })).toThrow()
  expect(() => imageBytes({ ...tiny, name: "../image.png" })).toThrow()
  const bytes = Buffer.alloc(1100 * 1024)
  Buffer.from(tiny.data, "base64").copy(bytes)
  const large = { ...tiny, data: bytes.toString("base64") }
  expect(() => validateImages([large, large])).toThrow("total")
})

test("inline snapshots require a bijection and keep IDs through restore, recovery and history", async () => {
  const records = new Map<string, MessageRecord>(), deliveries: Delivery[] = []
  const inbox = new Inbox({
    async get(id) { return structuredClone(records.get(id)) },
    async set(record) { records.set(record.messageID, structuredClone(record)) },
    async *all() { yield* records.values() },
  }, async title => ({ title, sessionStatus: "known", projectStatus: "ok", projects: [] }))
  const replies = new Replies(inbox, async delivery => { deliveries.push(delivery); return "admitted" })
  const message = await inbox.publish("owner", { requestID: "inline", priority: "info", body: "Image fixture" })
  const images = [{ ...tiny, id: "image-b" }, { ...tiny, id: "image-a" }]
  const text = "Compare \uFFFC with \uFFFC; leave [attachment 1: typed] as text."
  const draft = { kind: "followup" as const, text, requestID: "inline-reply", images }
  for (const invalid of [
    { ...draft, images: [images[0]!, images[0]!] },
    { ...draft, images: [images[0]!, tiny] },
    { ...draft, text: "One \uFFFC" },
    { ...draft, images: [] },
    { ...draft, text: "No anchors" },
  ]) {
    await expect(replies.save(message.messageID, "user", invalid)).rejects.toThrow("unique image ID")
    await expect(replies.submit(message.messageID, "user", invalid, AbortSignal.abort())).rejects.toThrow("unique image ID")
  }
  await replies.save(message.messageID, "user", draft)
  expect(await replies.draft(message.messageID, "user")).toEqual(draft)
  const saved = await replies.submit(message.messageID, "user", draft, AbortSignal.abort())
  expect(saved.status).toBe("pending")
  await replies.recover(new AbortController().signal)
  expect(deliveries[0]!.text).toEndWith("Compare [attachment 1: fixture.png] with [attachment 2: fixture.png]; leave [attachment 1: typed] as text.")
  expect(deliveries[0]!.images).toEqual(images)
  await expect(replies.submit(message.messageID, "user", { ...draft, images: [...images].reverse() }, AbortSignal.abort())).rejects.toThrow("different content")
  const admitted = await replies.submit(message.messageID, "user", draft, new AbortController().signal)
  expect(admitted.id).toBe(saved.id)
  expect(admitted.status).toBe("admitted")
  expect(deliveries).toHaveLength(1)
  const history = await inbox.history(message.threadID)
  const row = history.items.find(row => row.activity?.type === "reply")
  expect(row?.activity).toMatchObject({ reply: { text, images: images.map(({ name, mime, id }) => ({ name, mime, id, size: imageBytes(tiny).length })) } })
  expect(JSON.stringify(history)).not.toContain(tiny.data)
  const record = records.get(message.messageID)!
  record.replies![0]!.text = `\uFFFC${"x".repeat(4096)}\uFFFC`
  expect(replyPreview(record)[0]?.images?.map(image => image.id)).toEqual(["image-b"])
})

test("local file selection snapshots bytes; refuses disguised images, symlinks, oversized files and aggregate overflow", async () => {
  const directory = await mkdtemp(join(tmpdir(), "inbox-image-test-"))
  try {
    const file = join(directory, "fixture.png")
    await writeFile(file, Buffer.from(tiny.data, "base64"))
    const images = await importReplyImages([file])
    await rm(file)
    expect(images).toEqual([tiny])
    await writeFile(file, "not a PNG")
    await expect(importReplyImages([file])).rejects.toThrow("Could not attach")
    await symlink(file, join(directory, "link.png"))
    await expect(importReplyImages([join(directory, "link.png")])).rejects.toThrow()
    await writeFile(file, Buffer.alloc(2097153))
    await expect(importReplyImages([file])).rejects.toThrow("2 MiB")
    await expect(importReplyImages([file], [tiny, tiny, tiny, tiny])).rejects.toThrow("4 images")
  } finally { await rm(directory, { recursive: true, force: true }) }
})
