import { configuredInbox } from "../federation/configured"

// A status item observes the shared service; it must not start a stopped one.
const inbox = await configuredInbox()
try {
  const counts = await inbox.api.unreadCounts()
  const warning = inbox.warning()
  // The installed tray understands only complete totals. Its existing failure
  // state is "?", so never present partial totals as a complete zero/low count.
  if (warning) process.exitCode = 1
  else console.log(JSON.stringify(counts))
} catch {
  process.exitCode = 1
} finally {
  await inbox.close()
}
