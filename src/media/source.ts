/** A view-only sentinel: it cannot name a local file or a network resource. */
const unavailable = "inbox-unavailable:"
export function unavailableEvidence(host: string) {
  return unavailable + encodeURIComponent(`Evidence unavailable here: this attachment belongs to ${host}.`)
}
export function evidenceUnavailable(source: string): string | undefined {
  if (!source.startsWith(unavailable)) return
  try { return decodeURIComponent(source.slice(unavailable.length)) }
  catch { return "Evidence unavailable on this host." }
}
export function loopbackHost(hostname: string) {
  const host = hostname.replace(/\.$/, "").toLowerCase()
  return host === "localhost" || host.endsWith(".localhost") || /^127\./.test(host) ||
    ["[::1]", "[::]", "0.0.0.0"].includes(host) || /^\[::ffff:7f[\da-f]{2}:/.test(host)
}
export function portableEvidence(source: string) {
  try {
    const url = new URL(source)
    if (!["http:", "https:"].includes(url.protocol) || url.username || url.password || loopbackHost(url.hostname)) return false
    // Private/link-local endpoints are also host-specific; don't fetch them on
    // the reader's machine. Ordinary public HTTP(S) evidence stays usable.
    const host = url.hostname
    return !/^(?:10\.|192\.168\.|169\.254\.|0\.|172\.(?:1[6-9]|2\d|3[01])\.|100\.(?:6[4-9]|[7-9]\d|1[01]\d|12[0-7])\.)/.test(host) &&
      !/^\[(?:f[cd]|fe[89ab]|::ffff:)/i.test(host) && (host.includes(".") || host.startsWith("["))
  } catch { return false }
}
