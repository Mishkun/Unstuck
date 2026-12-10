import { serveCounts } from "./worker-loop"

const controller = new AbortController()
const stop = () => controller.abort()
process.once("SIGTERM", stop)
process.once("SIGINT", stop)

try {
  await serveCounts({
    input: process.stdin,
    output: process.stdout,
    signal: controller.signal,
    open: async () => {
      const { configuredInbox } = await import("../federation/configured")
      return configuredInbox()
    },
  })
} catch {
  // The protocol is the sole output; errors may contain private SDK details.
} finally {
  // Also ends any uncancellable local SDK read after bounded close on EOF/signal.
  process.exit(0)
}
