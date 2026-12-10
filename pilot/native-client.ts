import { request } from "node:http"

/** Local trusted-OS-user transport to the one plugin process that owns the DB. */
export async function nativeRequest(operation: string, payload: unknown, signal?: AbortSignal): Promise<any> {
  const socketPath = process.env.AH_PILOT_SERVICE
  if (!socketPath?.startsWith("/")) throw new Error("Missing private AH_PILOT_SERVICE socket")
  signal?.throwIfAborted()
  const body = JSON.stringify({ operation, payload })
  return new Promise((resolve, reject) => {
    const req = request({ socketPath, signal, path: "/command", method: "POST",
      headers: { "content-type": "application/json", "content-length": Buffer.byteLength(body) } }, res => {
      const chunks: Buffer[] = []
      let size = 0
      res.on("data", (chunk: Buffer) => {
        size += chunk.length
        if (size > 16 * 1024 * 1024) req.destroy(new Error("Native response exceeds size limit"))
        else chunks.push(chunk)
      })
      res.on("error", reject)
      res.on("end", () => {
        try {
          const message = JSON.parse(Buffer.concat(chunks).toString())
          if (res.statusCode !== 200 || !message.ok) throw new Error(message.error || "Private command failed")
          resolve(message.result)
        } catch (error) { reject(error) }
      })
    })
    req.setTimeout(60_000, () => req.destroy(new Error("Native response timeout; inspect state before retry")))
    req.on("error", reject)
    req.end(body)
  })
}
