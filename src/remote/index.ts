import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process"
import { randomBytes, timingSafeEqual } from "node:crypto"
import { readFile } from "node:fs/promises"
import { createServer, type ServerResponse } from "node:http"
import { homedir } from "node:os"
import { join } from "node:path"
import type { Socket } from "node:net"
import type { Endpoint } from "@opencode/client/service"
import { REMOTE_BRIDGE } from "./bridge"

/** serviceFile: a private OpenCode registration on the remote host (dev instances); default is the host's shared service. */
export type RemoteSource = { label: string; sshHost: string; directory: string; serviceFile?: string }

export function validateRemoteSource(value: unknown): RemoteSource {
  const source = value as Partial<RemoteSource> | null
  if (!source || typeof source !== "object" || Array.isArray(source)
    || Object.keys(source).some(key => !["label", "sshHost", "directory", "serviceFile"].includes(key))
    || (source.serviceFile !== undefined && (typeof source.serviceFile !== "string"
      || !/^\/[A-Za-z0-9_.\/-]+$/.test(source.serviceFile) || source.serviceFile.includes("..")))
    || typeof source.label !== "string" || !source.label.trim() || source.label.length > 100
    || typeof source.sshHost !== "string" || !/^[A-Za-z0-9][A-Za-z0-9._-]{0,252}$/.test(source.sshHost)
    || typeof source.directory !== "string" || !source.directory.startsWith("/")
    || /[\x00-\x1f\x7f]/.test(source.directory + source.label + source.sshHost)) {
    throw Error("Invalid private inbox source configuration")
  }
  return { label: source.label, sshHost: source.sshHost, directory: source.directory, ...(source.serviceFile ? { serviceFile: source.serviceFile } : {}) }
}

export async function readRemoteSource(file = process.env.ASYNC_INBOX_SOURCES_FILE || join(process.env.XDG_CONFIG_HOME || join(homedir(), ".config"), "opencode", "async-inbox-sources.json")): Promise<RemoteSource | undefined> {
  let text: string
  try { text = await readFile(file, "utf8") }
  catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return
    throw Error("Unable to read private inbox source configuration")
  }
  try {
    const config = JSON.parse(text)
    if (!config || typeof config !== "object" || Array.isArray(config)
      || Object.keys(config).some(key => key !== "remote")) throw Error()
    return config.remote === undefined ? undefined : validateRemoteSource(config.remote)
  } catch { throw Error("Invalid private inbox source configuration") }
}

// No forwarding/listening on the remote host. The sole encrypted channel is SSH
// stdio; one multiplexed process serves SDK HTTP + SSE and short-lived counts.
// Ignore inherited multiplexing/forwarding/agent settings; host keys must exist.
export function sshArguments(source: RemoteSource): string[] {
  validateRemoteSource(source)
  const service = source.serviceFile ? `ASYNC_INBOX_SERVICE_FILE='${source.serviceFile}' ` : ""
  const command = service + "python3 -u -c '" + REMOTE_BRIDGE.replaceAll("'", "'\\''") + "'"
  return [
    "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes",
    "-o", "IdentitiesOnly=yes", "-o", "ForwardAgent=no", "-o", "ForwardX11=no",
    "-o", "ClearAllForwardings=yes", "-o", "ControlMaster=no", "-o", "ControlPath=none",
    "-o", "ControlPersist=no", "-o", "PermitLocalCommand=no", "-o", "RequestTTY=no",
    "-o", "ConnectTimeout=2", "-o", "ConnectionAttempts=1",
    "-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=1",
    source.sshHost, command,
  ]
}

export type TransportOptions = {
  spawnSSH?: (args: string[]) => ChildProcessWithoutNullStreams
  startupTimeoutMs?: number
  requestTimeoutMs?: number
}

/** Testable owner of one authenticated, loopback-only SDK endpoint. */
export function createRemoteTransport(source: RemoteSource, options: TransportOptions = {}) {
  validateRemoteSource(source)
  const password = randomBytes(32).toString("base64url")
  const authorization = Buffer.from("Basic " + Buffer.from("opencode:" + password).toString("base64"))
  const pending = new Map<number, { response: ServerResponse; timer: ReturnType<typeof setTimeout> }>()
  const sockets = new Set<Socket>()
  let process: ChildProcessWithoutNullStreams | undefined
  let starting: Promise<void> | undefined
  let listening: Promise<Endpoint> | undefined
  let closed = false, sequence = 0
  const error = () => Error("Private remote inbox unavailable")
  function failRequests() {
    for (const { response, timer } of pending.values()) {
      clearTimeout(timer)
      if (!response.headersSent) response.writeHead(502)
      response.end()
    }
    pending.clear()
  }
  function send(frame: object) {
    if (!process || process.killed || !process.stdin.writable) throw error()
    process.stdin.write(JSON.stringify(frame) + "\n")
  }
  function stop(child: ChildProcessWithoutNullStreams) {
    child.stdin.destroy()
    child.kill("SIGTERM")
    const force = setTimeout(() => child.kill("SIGKILL"), 250)
    force.unref()
    child.once("close", () => clearTimeout(force))
  }
  async function start() {
    if (closed) throw error()
    if (starting) return starting
    if (process && !process.killed) return
    starting = new Promise<void>((resolve, reject) => {
      const child = (options.spawnSSH ?? (args => spawn("/usr/bin/ssh", args, { stdio: "pipe" })))(sshArguments(source))
      process = child
      let buffer = "", ready = false
      const timeout = setTimeout(() => { stop(child); reject(error()) }, options.startupTimeoutMs ?? 3500)
      const fail = () => {
        clearTimeout(timeout)
        if (process === child) { process = undefined; failRequests() }
        reject(error())
      }
      child.on("error", fail)
      child.on("close", fail)
      child.stdin.on("error", () => {})
      // Discard SSH diagnostics: no ambient remote banner/error may reach logs.
      child.stderr.resume()
      child.stdout.on("data", (chunk: Buffer) => {
        buffer += chunk.toString("utf8")
        if (buffer.length > 2 * 1024 * 1024) { stop(child); fail(); return }
        let newline: number
        while ((newline = buffer.indexOf("\n")) >= 0) {
          const line = buffer.slice(0, newline)
          buffer = buffer.slice(newline + 1)
          try {
            const frame = JSON.parse(line)
            if (frame.ready === true && !ready) { ready = true; clearTimeout(timeout); resolve(); continue }
            const item = pending.get(frame.id)
            if (!item) continue
            if (frame.error) {
              if (!item.response.headersSent) item.response.writeHead(502)
              item.response.end()
            } else if (frame.status) {
              item.response.writeHead(frame.status, frame.headers)
              item.response.flushHeaders()
              if (String(frame.headers?.["Content-Type"] ?? frame.headers?.["content-type"] ?? "").includes("text/event-stream")) {
                clearTimeout(item.timer)
              }
            } else if (frame.body) item.response.write(Buffer.from(frame.body, "base64"))
            else if (frame.end) item.response.end()
          } catch { stop(child); fail(); return }
        }
      })
    }).finally(() => { starting = undefined })
    return starting
  }
  const server = createServer(async (request, response) => {
    const given = Buffer.from(request.headers.authorization ?? "")
    if (given.length !== authorization.length || !timingSafeEqual(given, authorization)) {
      response.writeHead(401).end()
      return
    }
    if (!request.url?.startsWith("/api/")) { response.writeHead(404).end(); return }
    const id = ++sequence
    try {
      const chunks: Buffer[] = []
      let size = 0
      for await (const chunk of request) {
        size += chunk.length
        if (size > 4 * 1024 * 1024) { response.writeHead(413).end(); return }
        chunks.push(chunk)
      }
      await start()
      if (response.destroyed || closed) return
      const timer = setTimeout(() => {
        if (!response.headersSent) response.writeHead(504)
        response.end()
      }, options.requestTimeoutMs ?? 15000)
      pending.set(id, { response, timer })
      response.on("close", () => {
        clearTimeout(timer)
        pending.delete(id)
        try { send({ cancel: id }) } catch {}
      })
      const headers = { ...request.headers }
      delete headers.authorization
      delete headers.host
      send({ id, method: request.method, path: request.url, headers, body: Buffer.concat(chunks).toString("base64") })
    } catch {
      if (!response.headersSent) response.writeHead(502)
      response.end()
    }
  })
  server.on("connection", socket => { sockets.add(socket); socket.once("close", () => sockets.delete(socket)) })
  async function endpoint(): Promise<Endpoint> {
    await start()
    if (closed) throw error()
    if (!listening) listening = new Promise<Endpoint>((resolve, reject) => {
      server.once("error", () => reject(error()))
      server.listen(0, "127.0.0.1", () => {
        const address = server.address()
        if (!address || typeof address === "string") { reject(error()); return }
        resolve({ url: `http://127.0.0.1:${address.port}`, auth: { type: "basic", username: "opencode", password } })
      })
    })
    return listening
  }
  async function close() {
    if (closed) return
    closed = true
    failRequests()
    for (const socket of sockets) socket.destroy()
    server.close()
    const child = process
    process = undefined
    if (child) {
      stop(child)
      await new Promise<void>(resolve => {
        const timer = setTimeout(resolve, 500)
        child.once("close", () => { clearTimeout(timer); resolve() })
      })
    }
  }
  return { endpoint, close }
}

const transports = new Map<string, ReturnType<typeof createRemoteTransport>>()
export function remoteEndpoint(source: RemoteSource): Promise<Endpoint> {
  validateRemoteSource(source)
  const key = JSON.stringify(source)
  let transport = transports.get(key)
  if (!transport) { transport = createRemoteTransport(source); transports.set(key, transport) }
  return transport.endpoint()
}

/** Call from the pane / one-shot counts finally block; bounded even with active SSE. */
export async function closeRemoteTransports(): Promise<void> {
  const current = [...transports.values()]
  transports.clear()
  await Promise.all(current.map(transport => transport.close()))
}
