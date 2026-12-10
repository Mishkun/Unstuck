import { realpath } from "node:fs/promises"
import { isAbsolute, relative, resolve } from "node:path"
import { projectPath } from "./work"

export function nativeProjectFiles() {
  const files = process.env.AH_PILOT_FILES
  const socket = process.env.AH_PILOT_SERVICE
  if (!files && !socket) return
  if (!files || !isAbsolute(files) || files.includes("\0") || !socket || !isAbsolute(socket) || socket.includes("\0"))
    throw new Error("Native Projects requires absolute AH_PILOT_FILES and AH_PILOT_SERVICE paths")
  return files
}

export async function nativeProjectRequest(files: string, operation: string, payload: object = {}, signal?: AbortSignal) {
  const { nativeRequest } = await import("../../pilot/native-client")
  return nativeRequest(operation, { ...payload, files }, signal)
}

// Keep the existing ProjectSource and attribution consumers' record shapes.
// No native read or link is allowed to fall through to the pj executable.
export function nativeProjectReader(files: string) {
  return async (cwd: string, args: string[], signal: AbortSignal) => {
    signal.throwIfAborted()
    const root = await realpath(files)
    signal.throwIfAborted()
    const dir = resolve(cwd)
    const request = (operation: string, payload: object) => nativeProjectRequest(root, operation, payload, signal)
    const reply = (data: object) => ({ version: 1, ok: true, data })
    if (args[0] === "list") {
      if (dir !== root) throw new Error("Native catalog workspace mismatch")
      const sessionOption = args.indexOf("--session")
      if (sessionOption !== -1 && !args[sessionOption + 1]) throw new Error("Missing session ID")
      const membersOnly = sessionOption !== -1 || args.includes("path,name,sessions")
      return reply({ projects: await request("consumer.projects.list", {
        archived: args.includes("--archived"), ...(sessionOption !== -1 && { session: args[sessionOption + 1] }),
        membersOnly,
      }) })
    }
    if (args[0] === "root" && dir === root) return reply({ root, storage: "files" })
    const path = projectPath.parse(relative(root, dir))
    if (resolve(root, path) !== dir) throw new Error("Native project workspace mismatch")
    if (args[0] === "root") return reply({ root, storage: "files" })
    if (args[0] === "show") return reply({ project: await request("consumer.projects.get", { path }) })
    throw new Error("Operation does not use native Projects")
  }
}
