import { expect, test } from "bun:test"
import { connect } from "../../src/inbox/client"

test("old sources cannot silently drop images: probe is read-only and no write is attempted", async () => {
  const calls: string[] = []
  const server = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch(request) {
    calls.push(new URL(request.url).pathname.split("/").at(-1)!)
    return Response.json({ _tag: "RpcError", type: "rpc.method_not_found", message: "old plugin" }, { status: 400 })
  } })
  try {
    const c = await connect("/fixture", { url: server.url.href })
    const draft = { kind: "followup" as const, text: "Keep image", requestID: "fixture",
      images: [{ name: "fixture.png", mime: "image/png" as const,
        data: "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEklEQVR4nGP4z8DAAMIM/4EAAB/uBfsL2WiLAAAAAElFTkSuQmCC" }] }
    await expect(c.saveDraft("fixture", draft)).rejects.toThrow("Update its Inbox plugin")
    await expect(c.reply("fixture", draft)).rejects.toThrow("Update its Inbox plugin")
    expect(calls).toEqual(["imageCapabilities", "imageCapabilities"])
  } finally { server.stop(true) }
})

test("authenticated client retries only cold registration and paginates without retrying writes", async () => {
  const calls: string[] = []
  const cursors: (string | undefined)[] = []
  const unavailable = () => Response.json(
    { _tag: "RpcError", type: "rpc.unavailable", message: "not registered" }, { status: 400 },
  )
  const server = Bun.serve({
    hostname: "127.0.0.1", port: 0,
    async fetch(request) {
      if (request.headers.get("authorization") !== "Basic " + btoa("test:fixture")) {
        return new Response(null, { status: 401 })
      }
      const url = new URL(request.url)
      const method = url.pathname.split("/").at(-1)!
      calls.push(method)
      if (method !== "list") return unavailable()
      const { input } = await request.json()
      expect(url.searchParams.get("location[directory]")).toBe("/fixture")
      cursors.push(input.cursor)
      if (cursors.length === 1 || cursors.length > 3) return unavailable()
      const output = input.cursor ? { items: [{ messageID: "second" }] }
        : { items: [{ messageID: "first" }], next: "page-2" }
      return Response.json({ output })
    },
  })
  try {
    const connection = await connect("/fixture", {
      url: server.url.href, auth: { type: "basic", username: "test", password: "fixture" },
    })
    expect((await connection.list()).map(row => row.messageID)).toEqual(["first", "second"])
    expect(cursors).toEqual([undefined, undefined, "page-2"])
    await expect(connection.list()).rejects.toMatchObject({ type: "rpc.unavailable" })
    await expect(connection.acknowledge("first")).rejects.toMatchObject({ type: "rpc.unavailable" })
    expect(calls).toEqual(["list", "list", "list", "list", "acknowledge"])
  } finally {
    await server.stop(true)
  }
})
