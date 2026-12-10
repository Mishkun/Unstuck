import { homedir } from "node:os"
import { delimiter, join } from "node:path"

// Rex and launchd omit interactive PATH entries. pj is a shell script that
// invokes Node, so locating the pj executable alone is insufficient.
export function projectEnvironment() {
  const paths = [process.env.PATH || "/usr/bin:/bin", join(homedir(), ".local", "bin")]
  if (process.platform === "darwin") paths.push("/opt/homebrew/bin", "/usr/local/bin")
  return { ...process.env, PATH: paths.join(delimiter) }
}
