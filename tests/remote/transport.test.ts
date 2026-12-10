import { afterEach, describe, expect, test } from "bun:test"
import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process"
import { mkdtemp, mkdir, writeFile, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { createServer } from "node:http"
import { Service } from "@opencode/client/service"
import { createRemoteTransport, readRemoteSource, sshArguments, validateRemoteSource } from "../../src/remote"
import { REMOTE_BRIDGE } from "../../src/remote/bridge"

const source = { label: "example-host", sshHost: "example-host", directory: "/test/vault" }
const cleanup: Array<() => Promise<unknown>> = []
afterEach(async () => { for (const close of cleanup.splice(0).reverse()) await close() })

async function fixture() {
  const root = await mkdtemp(join(tmpdir(), "inbox-transport-test-"))
  cleanup.push(() => rm(root, { recursive: true, force: true }))
  await mkdir(join(root, "opencode"))
  const descriptor = join(root, "opencode", "service.json")
  const children: ChildProcessWithoutNullStreams[] = []
  const transport = createRemoteTransport(source, {
    spawnSSH: () => {
      const child = spawn("python3", ["-u", "-c", REMOTE_BRIDGE], {
        env: { ...process.env, XDG_STATE_HOME: root }, stdio: "pipe",
      })
      children.push(child)
      return child
    },
    startupTimeoutMs: 1000, requestTimeoutMs: 300,
  })
  cleanup.push(() => transport.close())
  return { root, descriptor, transport, children }
}

async function service(password = "test-only-password") {
  const requests: { authorization: string | undefined; url: string | undefined }[] = []
  const server = createServer((request, response) => {
    requests.push({ authorization: request.headers.authorization, url: request.url })
    if (request.headers.authorization !== "Basic " + Buffer.from("opencode:" + password).toString("base64")) {
      response.writeHead(401).end(); return
    }
    if (request.url === "/api/hang") return
    if (request.url === "/api/events") {
      response.writeHead(200, { "Content-Type": "text/event-stream" })
      response.write("data: connected\n\n")
      return
    }
    response.setHeader("Content-Type", "application/json")
    response.end(JSON.stringify({ ok: true, generation: password === "test-only-rotated" ? 2 : 1 }))
  })
  await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve))
  const port = (server.address() as { port: number }).port
  cleanup.push(async () => { server.closeAllConnections(); await new Promise<void>(resolve => server.close(() => resolve())) })
  return { url: `http://127.0.0.1:${port}`, password, requests, server }
}

async function register(file: string, remote: { url: string; password: string }) {
  await writeFile(file, JSON.stringify({ ...remote, pid: 1 }), { mode: 0o600 })
}

describe("private remote source", () => {
  test("optional exact config, invalid host and unsafe fields fail closed", async () => {
    const f = await fixture()
    const path = join(f.root, "config.json")
    expect(await readRemoteSource(path)).toBeUndefined()
    await writeFile(path, JSON.stringify({ remote: source }))
    expect(await readRemoteSource(path)).toEqual(source)
    for (const remote of [
      { ...source, sshHost: "-oProxyCommand=bad" }, { ...source, sshHost: "user@host" },
      { ...source, sshHost: "ssh://host" }, { ...source, sshHost: "two hosts" },
      { ...source, sshHost: "example-host\n" },
      { ...source, directory: "~/relative" }, { ...source, password: "forbidden" },
    ]) {
      await writeFile(path, JSON.stringify({ remote }))
      await expect(readRemoteSource(path)).rejects.toThrow("Invalid private inbox source")
    }
    expect(() => validateRemoteSource(null)).toThrow()
  })

  test("SSH cannot prompt, trust new hosts, expose ports, or reuse ambient control sockets", () => {
    const args = sshArguments(source)
    for (const setting of ["BatchMode=yes", "StrictHostKeyChecking=yes", "IdentitiesOnly=yes",
      "ForwardAgent=no", "ClearAllForwardings=yes", "ControlPath=none", "ControlPersist=no",
      "ConnectTimeout=2"]) {
      expect(args).toContain(setting)
    }
    expect(args.some(arg => arg.startsWith("AddressFamily="))).toBe(false)
    expect(args).not.toContain("-L")
    expect(args).not.toContain("-R")
    expect(args).not.toContain("-D")
    expect(args.at(-2)).toBe("example-host")
    expect(sshArguments({ ...source, sshHost: "host.example.test" }).at(-2)).toBe("host.example.test")
  })

  test("a dev instance can pin a private remote service registration; unsafe paths fail closed", async () => {
    const f = await fixture()
    const path = join(f.root, "dev.json")
    const dev = { ...source, serviceFile: "/Users/me/.cache/async-inbox-dev/t1/state/opencode/service.json" }
    await writeFile(path, JSON.stringify({ remote: dev }))
    expect(await readRemoteSource(path)).toEqual(dev)
    expect(sshArguments(dev).at(-1)).toStartWith(`ASYNC_INBOX_SERVICE_FILE='${dev.serviceFile}' python3 -u -c '`)
    expect(sshArguments(source).at(-1)).toStartWith("python3 -u -c '")
    for (const serviceFile of ["relative/service.json", "/a/../b", "/a/b'; rm -rf ~", "/a b", 7]) {
      await writeFile(path, JSON.stringify({ remote: { ...source, serviceFile } }))
      await expect(readRemoteSource(path)).rejects.toThrow("Invalid private inbox source")
    }
  })
})

describe("SSH bridge + SDK endpoint", () => {
  test("only loopback is bound, auth is required, descriptor credentials stay remote, channel reused", async () => {
    const f = await fixture()
    const remote = await service()
    await register(f.descriptor, remote)
    const endpoint = await f.transport.endpoint()
    expect(new URL(endpoint.url).hostname).toBe("127.0.0.1")
    expect(endpoint.auth?.password).not.toBe(remote.password)
    expect((await fetch(endpoint.url + "/api/info")).status).toBe(401)
    const headers = Service.headers(endpoint)
    expect(await (await fetch(endpoint.url + "/api/info", { headers })).json()).toEqual({ ok: true, generation: 1 })
    expect(await f.transport.endpoint()).toEqual(endpoint)
    expect(f.children).toHaveLength(1)
    expect(remote.requests).toHaveLength(1)
    expect(remote.requests[0]?.authorization).toBe("Basic " + Buffer.from("opencode:" + remote.password).toString("base64"))
  })

  test("descriptor port/password rotation works without endpoint, SDK, or SSH replacement", async () => {
    const f = await fixture()
    const first = await service(), second = await service("test-only-rotated")
    await register(f.descriptor, first)
    const endpoint = await f.transport.endpoint(), headers = Service.headers(endpoint)
    expect((await (await fetch(endpoint.url + "/api/info", { headers })).json()).generation).toBe(1)
    await register(f.descriptor, second)
    expect((await (await fetch(endpoint.url + "/api/info", { headers })).json()).generation).toBe(2)
    expect(f.children).toHaveLength(1)
  })

  test("missing descriptor fails without starting a service; diagnostics stay generic", async () => {
    const f = await fixture()
    await expect(f.transport.endpoint()).rejects.toThrow("Private remote inbox unavailable")
    expect(f.children).toHaveLength(1)
    expect(f.children[0]?.exitCode).not.toBeNull()
  })

  test("non-loopback, credentialless, and malformed descriptors fail closed", async () => {
    for (const descriptor of [
      { url: "http://0.0.0.0:1234", password: "test-only" },
      { url: "http://127.0.0.1:1234" },
      { url: "http://evil.example:1234", password: "test-only" },
      { url: "http://127.0.0.1:1234/other", password: "test-only" },
    ]) {
      const f = await fixture()
      await writeFile(f.descriptor, JSON.stringify(descriptor))
      await expect(f.transport.endpoint()).rejects.toThrow("Private remote inbox unavailable")
    }
  })

  test("dropped SSH channel reconnects on next read without retrying mutations", async () => {
    const f = await fixture(), remote = await service()
    await register(f.descriptor, remote)
    const endpoint = await f.transport.endpoint()
    const child = f.children[0]!
    const stopped = new Promise(resolve => child.once("close", resolve))
    child.kill("SIGKILL")
    await stopped
    expect((await fetch(endpoint.url + "/api/info", { headers: Service.headers(endpoint) })).status).toBe(200)
    expect(f.children).toHaveLength(2)
    expect(remote.requests).toHaveLength(1)
  })

  test("interrupted POST is reported unavailable, never replayed", async () => {
    const f = await fixture(), remote = await service()
    await register(f.descriptor, remote)
    const endpoint = await f.transport.endpoint()
    const received = new Promise<void>(resolve => remote.server.once("request", () => resolve()))
    const result = fetch(endpoint.url + "/api/hang", { method: "POST", body: "{}", headers: Service.headers(endpoint) })
    await received
    f.children[0]!.kill("SIGKILL")
    expect((await result).status).toBe(502)
    expect(f.children).toHaveLength(1)
    expect(remote.requests).toHaveLength(1)
  })

  test("SSE streams immediately and close terminates active stream + child within a bound", async () => {
    const f = await fixture(), remote = await service()
    await register(f.descriptor, remote)
    const endpoint = await f.transport.endpoint()
    const response = await fetch(endpoint.url + "/api/events", { headers: Service.headers(endpoint) })
    const reader = response.body!.getReader()
    const first = await reader.read()
    expect(new TextDecoder().decode(first.value)).toContain("connected")
    const before = performance.now()
    await f.transport.close()
    expect(performance.now() - before).toBeLessThan(800)
    expect(f.children.every(child => child.exitCode !== null || child.signalCode !== null)).toBe(true)
    await expect(f.transport.endpoint()).rejects.toThrow("Private remote inbox unavailable")
    await reader.cancel().catch(() => {})
  })

  test("stalled request times out; shutdown and startup cancellation stay bounded", async () => {
    const f = await fixture(), remote = await service()
    await register(f.descriptor, remote)
    const endpoint = await f.transport.endpoint()
    expect((await fetch(endpoint.url + "/api/hang", { headers: Service.headers(endpoint) })).status).toBe(504)
    const transport = createRemoteTransport(source, {
      spawnSSH: () => spawn("python3", ["-c", "import time; time.sleep(60)"], { stdio: "pipe" }),
      startupTimeoutMs: 100,
    })
    cleanup.push(() => transport.close())
    await expect(transport.endpoint()).rejects.toThrow("Private remote inbox unavailable")
    const before = performance.now()
    await transport.close()
    expect(performance.now() - before).toBeLessThan(800)
  })
})
