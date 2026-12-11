import { OpenCode, withMediaRefs } from "@opencode/client"
import { OpenCode as EffectOpenCode } from "@opencode/client/effect"
import { Service, type Endpoint } from "@opencode/client/service"
import { Effect, Option, Schedule, Stream } from "effect"
import { FetchHttpClient, HttpClient, HttpClientRequest } from "effect/http"
import { InboxRpc } from "../plugin/rpc"
import { ImageRepliesUnavailable } from "../replies/images"
import { SessionHistoryTooLarge } from "./session-history"
import type { Draft, List, Page } from "../inbox/model"
import { readSenderStatus } from "../inbox/sender-status"
import type { ChecklistSend, StepEdit } from "../checklist/schema"
import type { BundleSend } from "../forms/bundle"
import { nativeForms } from "../forms/native"
import { pendingNativeIDs } from "../unread/native"
import type { ReadItem } from "../unread/service"
import type { TriageState } from "../triage/service"
export type { TriageState } from "../triage/service"

// The Effect SDK validates JSON before serialization. Optional JS fields
// must be absent, rather than present with the value undefined.
function omitUndefined<T extends object>(input: T): T {
  return Object.fromEntries(Object.entries(input).filter(([, value]) => value !== undefined)) as T
}

export async function connect(directory = process.cwd(), endpoint?: Endpoint) {
  const service = endpoint ?? await Service.ensure()
  const headers = Service.headers(service)
  // Forms and project adapters also expose the public Promise SDK to their callers.
  const client = OpenCode.make({ baseUrl: service.url, headers })
  const http = HttpClient.HttpClient.pipe(
    Effect.map(client => headers ? HttpClient.mapRequest(client, HttpClientRequest.setHeaders(headers)) : client),
    Effect.provide(FetchHttpClient.layer),
  )
  const effectClient = await Effect.runPromise(EffectOpenCode.make({ baseUrl: service.url }).pipe(
    Effect.provideServiceEffect(HttpClient.HttpClient, http),
  ))
  const rpc = effectClient.rpc(InboxRpc)
  const mediaClient = withMediaRefs(client)
  const options = { location: { directory } }
  let ready = false
  const coldRegistration = Schedule.spaced(125).pipe(Schedule.upTo({ duration: 5000 }))
  function initialRead<T, E>(fetch: Effect.Effect<T, E>) {
    return fetch.pipe(
      Effect.timeout(10000),
      Effect.retry({
        schedule: coldRegistration,
        while: error => !ready && (error as { type?: string })?.type === "rpc.unavailable",
      }),
      Effect.tap(() => Effect.sync(() => { ready = true })),
    )
  }
  function read<T, E>(fetchPage: (cursor?: string) => Effect.Effect<Page<T>, E>) {
    return Effect.runPromise(Stream.paginate(undefined as string | undefined, cursor =>
      initialRead(fetchPage(cursor)).pipe(Effect.map(page => [page.items, Option.fromNullishOr(page.next)] as const)),
    ).pipe(Stream.runCollect))
  }
  const call = <T, E>(request: Effect.Effect<T, E>, signal?: AbortSignal) =>
    Effect.runPromise(request.pipe(Effect.timeout(10000)), {signal})
  async function requireImages(draft: Draft) {
    if (!draft.images?.length) return
    try {
      const capability = await call(rpc.imageCapabilities({}, options))
      if (capability.version < 2 && draft.images.some(image => image.id !== undefined)) throw new ImageRepliesUnavailable()
    }
    catch { throw new ImageRepliesUnavailable() }
  }
  return {
    client, service, directory,
    senderStatus: (sessionID: string) => readSenderStatus(client, sessionID),
    triageState: (): Promise<TriageState[]> => Effect.runPromise(initialRead(rpc.triageState({}, options))),
    setTriage: (items: ReadItem[], until: number | null | "restore"): Promise<void> =>
      call(rpc.setTriage({items, until}, options).pipe(Effect.asVoid)),
    unreadCounts: async () => {
      const nativeIDs = await pendingNativeIDs(nativeForms(client))
      return Effect.runPromise(initialRead(rpc.unreadCounts({nativeIDs},options)))
    },
    markRead: (items: ReadItem[]) => call(rpc.markRead({items},options).pipe(Effect.asVoid)),
    readState: (items: ReadItem[]): Promise<ReadItem[]> => Effect.runPromise(initialRead(rpc.readState({items}, options))),
    attribution: (sessionID: string, signal?: AbortSignal) => call(rpc.attribution({sessionID},options), signal),
    list: (filters: List = {}) => read(cursor => rpc.list(omitUndefined({ ...filters, cursor }), options)),
    history: (threadID: string) => read(cursor => rpc.history(omitUndefined({ threadID, cursor }), options)),
    sessionHistoryInbox: (sessionID: string, signal: AbortSignal) =>
      Effect.runPromise(initialRead(rpc.sessionHistoryInbox({sessionID}, options)).pipe(
        Effect.mapError(error => (error as {type?: string})?.type === "history_too_large"
          ? new SessionHistoryTooLarge()
          : error),
      ), {signal}),
    async *sessionHistoryNative(sessionID: string, signal: AbortSignal) {
      let cursor: string | undefined
      const seen = new Set<string>()
      do {
        signal.throwIfAborted()
        const page = await mediaClient.message.list({sessionID, limit: 100,
          ...(cursor ? {cursor} : {order: "desc"})}, {signal})
        yield* page.data
        cursor = page.cursor.next ?? undefined
        if (cursor) {
          if (seen.has(cursor)) throw Error("Session history cursor did not advance")
          seen.add(cursor)
        }
      } while (cursor)
    },
    getDraft: (messageID: string) => call(rpc.getDraft({messageID},options).pipe(Effect.map(r=>r.draft))),
    getChecklist: (messageID: string) => call(rpc.getChecklist({messageID},options)),
    getQuestions: (messageID: string) => call(rpc.getQuestions({messageID},options)),
    sendQuestions: (messageID: string, input: Omit<BundleSend, "messageID">) =>
      call(rpc.sendQuestions({messageID,...input},options)),
    setChecklistStep: (messageID: string, stepID: string, patch: StepEdit) =>
      call(rpc.setChecklistStep(omitUndefined({messageID,stepID,...patch}),options)),
    sendChecklist: (messageID: string, input: ChecklistSend) =>
      call(rpc.sendChecklist(omitUndefined({messageID,...input}),options)),
    saveDraft: async (messageID: string, draft: Draft) => {
      await requireImages(draft)
      return call((draft.images?.length ? rpc.saveImageDraft : rpc.saveDraft)({messageID,draft:omitUndefined(draft)},options))
    },
    discardDraft: (messageID: string) => call(rpc.discardDraft({messageID},options)),
    acknowledge: (messageID: string) => call(rpc.acknowledge({messageID},options)),
    reply: async (messageID: string, draft: Draft) => {
      await requireImages(draft)
      return call((draft.images?.length ? rpc.replyImages : rpc.reply)(omitUndefined({messageID,...draft}),options))
    },
    watch: (fn: () => void) => client.rpc(InboxRpc).events.on("changed", fn),
  }
}
type Connected = Awaited<ReturnType<typeof connect>>
// Older plugins and injected clients may not implement receipt lookup yet.
export type Connection = Omit<Connected, "readState"> & Partial<Pick<Connected, "readState">>
