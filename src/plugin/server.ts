import { Plugin, Tool } from "@opencode/plugin/effect"
import { Goal } from "@opencode/schema/goal"
import { Effect, Fiber, Scope } from "effect"
import { z } from "zod"
import { Inbox } from "../inbox/application"
import { AsyncBoundary, asyncStorage, toPromise, recordStore, receiptStore, projectLookup, projectRoot, syntheticAdmission, readGoalAttribution, deliverGoalNotice } from "./adapters"
import { InboxRpc, agentPublishInput, agentUpdateInput, historyInput } from "./rpc"
import { Replies, startRecovery } from "../replies/service"
import { IMAGE_CAPABILITIES } from "../replies/images"
import { Unread } from "../unread/service"
import { Triage, type TriageState } from "../triage/service"
import { GoalNotices } from "../goals/service"
import { startGoalNotices } from "../goals/listener"
import { startIdleHandoff } from "../idle/service"
import { providerStopAdmission, startProviderStop } from "../idle/provider-stop"
import { bindReview, reviewEnded } from "../review/registry"
import { ChecklistChanged } from "../checklist/schema"
import { QuestionBundleRejected } from "../forms/bundle"
import { nativeProjectFiles } from "../projects/native"
import { nativeSettlementTools, projectSettlement, settlementApply, settlementAsk } from "../projects/settlement"
import { sessionHistoryInbox, SessionHistoryTooLarge } from "../inbox/session-history"

export default Plugin.define({
  id: "opencode-async-inbox",
  effect: ctx => Effect.gen(function* () {
    const boundary = new AsyncBoundary()
    const workScope = yield* Scope.make()
    const native = <A, E>(work: Effect.Effect<A, E>) => Effect.suspend(() => {
      if (boundary.lifetime.signal.aborted) return Effect.die(new Error("Inbox plugin is closing"))
      return work.pipe(
        Effect.forkIn(workScope),
        Effect.flatMap(fiber => Fiber.join(fiber).pipe(Effect.onInterrupt(() => Fiber.interrupt(fiber)))),
      )
    })
    // Undeclared failures remain RPC defects, as in the Promise plugin adapter.
    const call = <A>(run: (signal: AbortSignal) => Promise<A>) => boundary.effect(run).pipe(Effect.orDie)
    const toolCall = <A>(run: () => Promise<A>) => boundary.effect(run).pipe(
      Effect.mapError(error => new Tool.Error({ message: error instanceof Error ? error.message : String(error), error })),
    )
    const inbox = new Inbox(recordStore(ctx.storage), projectLookup(ctx), async messageID => {
      await toPromise(rpc.events.emit("changed", { messageID }))
    }, {bindReview, reviewEnded})
    class ScopedReplies extends Replies {
      override recoverEffect(signal: AbortSignal) {
        return native(super.recoverEffect(signal))
      }
    }
    const replies = new ScopedReplies(inbox, providerStopAdmission(ctx, syntheticAdmission(ctx)))
    const storage = asyncStorage(ctx.storage)
    const triage = new Triage(inbox.store, {
      get: async () => (await storage.get("triage/v1") as TriageState[] | undefined) ?? [],
      set: items => storage.set("triage/v1", items),
    }, async messageID => { await toPromise(rpc.events.emit("changed", { messageID })) })
    const unread = new Unread(inbox.store, receiptStore(ctx.storage), () => triage.state())
    // The local service authenticates one OS user's clients. Never accept an
    // author from the caller or expose the private draft RPCs as agent tools.
    const author = "local-user"
    const rpc = yield* ctx.rpc.register(InboxRpc, {
      imageCapabilities: () => Effect.succeed(IMAGE_CAPABILITIES),
      triageState: () => call(() => triage.state()),
      setTriage: ({items, until}) => call(async () => { await triage.set(items, until); return {} }),
      unreadCounts: ({nativeIDs}) => call(() => unread.counts(nativeIDs)),
      readState: ({items}) => call(() => unread.readState(items)),
      markRead: ({items}) => call(async () => { await unread.markRead(items); return {} }),
      projectRoot: () => call(async () => ({root: projectRoot(ctx)})),
      attribution: ({sessionID}) => call(() => inbox.attribution(sessionID)),
      publish: ({sessionID, ...input}) => native(inbox.publishEffect(sessionID, input)).pipe(Effect.orDie),
      update: ({sessionID, messageID, ...patch}) => call(() => inbox.update(sessionID, messageID, patch)),
      list: input => call(() => inbox.list(input)),
      history: ({threadID, limit, cursor}) => call(() => inbox.history(threadID, limit, cursor)),
      sessionHistoryInbox: ({sessionID}, context) =>
        boundary.effect(signal => sessionHistoryInbox(inbox.store, sessionID, signal)).pipe(
          Effect.catch(error => error instanceof SessionHistoryTooLarge
            ? Effect.fail(context.error("history_too_large", error.message, {}))
            : Effect.die(error)),
        ),
      getDraft: ({messageID}) => call(async () => ({draft: await replies.draft(messageID, author)})),
      saveDraft: ({messageID, draft}) => call(async () => { await replies.save(messageID, author, draft); return {} }),
      saveImageDraft: ({messageID, draft}) => call(async () => { await replies.save(messageID, author, draft); return {} }),
      replyImages: ({messageID, ...input}) => native(replies.submitEffect(messageID, author, input, boundary.lifetime.signal)).pipe(Effect.orDie),
      discardDraft: ({messageID}) => call(async () => { await replies.discard(messageID, author); return {} }),
      acknowledge: ({messageID}) => call(() => replies.acknowledge(messageID, author)),
      getChecklist: ({messageID}) => call(() => replies.getChecklist(messageID)),
      setChecklistStep: ({messageID, stepID, ...patch}) => call(() => replies.setChecklistStep(messageID, stepID, patch)),
      sendChecklist: ({messageID, ...input}, context) =>
        boundary.effect(signal => replies.sendChecklist(messageID, author, input, signal)).pipe(
          Effect.catch(error => error instanceof ChecklistChanged
            ? Effect.fail(context.error("checklist_changed",error.message,{}))
            : Effect.die(error)),
        ),
      getQuestions: ({messageID}) => call(() => replies.getQuestions(messageID)),
      sendQuestions: ({messageID, ...input}, context) =>
        boundary.effect(signal => replies.sendQuestions(messageID, author, input, signal)).pipe(
          Effect.catch(error => error instanceof QuestionBundleRejected
            ? Effect.fail(context.error("question_bundle_rejected", error.message, {}))
            : Effect.die(error)),
        ),
      reply: ({messageID, ...input}) => native(replies.submitEffect(messageID, author, input, boundary.lifetime.signal)).pipe(Effect.orDie),
    }).pipe(Effect.orDie)
    yield* Effect.addFinalizer(exit => Effect.gen(function* () {
      boundary.lifetime.abort()
      yield* Scope.close(workScope, exit)
      yield* Effect.promise(() => boundary.close())
    }))
    const nativeProjects = nativeProjectFiles()
    yield* ctx.tool.transform(editor => {
      editor.add({
        name: "inbox_project_settlement",
        description: nativeProjects ? nativeSettlementTools
          : "Ask the owner whether a project you are linked to is done using an ordinary async decision. Use recommend to select one choice and recommendation to explain why. Summarize done criteria, checked evidence, and what was not checked. After the owner answers, pass messageID to inbox_apply_project_settlement. For a fresh decision use a new request ID.",
        input: z.toJSONSchema(settlementAsk), options: { codemode: false },
        execute: (raw, context) => toolCall(async () => ({
          content: JSON.stringify(await projectSettlement(inbox, projectRoot(ctx), context.sessionID, author,
            { action: "ask", ...settlementAsk.parse(raw) })),
        })),
      })
      editor.add({
        name: "inbox_apply_project_settlement",
        description: nativeProjects ? nativeSettlementTools
          : "Process the admitted owner choice on a project settlement decision this session published. If awaiting_owner, wait for admission. Not yet keeps work open; a custom answer needs a fresh decision. Replaying a processed choice never changes work again.",
        input: z.toJSONSchema(settlementApply), options: { codemode: false },
        execute: (raw, context) => toolCall(async () => ({
          content: JSON.stringify(await projectSettlement(inbox, projectRoot(ctx), context.sessionID, author,
            { action: "apply", ...settlementApply.parse(raw) })),
        })),
      })
      editor.add({
        name: "inbox_history", description: "Read an inbox thread that this session started. Pass its threadID to review earlier messages, check for the user's acknowledgment, or check a reply's delivery status. If the result includes next, pass it as cursor to read the next page.",
        input: z.toJSONSchema(historyInput), options: { codemode: false },
        execute: (raw, context) => toolCall(async () => {
          const {threadID, limit, cursor} = historyInput.parse(raw)
          return {content: JSON.stringify(await inbox.history(threadID, limit, cursor, context.sessionID))}
        }),
      })
      editor.add({
        name: "inbox_publish",
        description: "Send a request or result to the user's inbox. State what you need or what happened in body. Add a card for choices, steps, a review link, or supporting material. Put details in card.brief."
          + " For independently answerable questions, publish an async decision with card.questions instead of recommendation and choices. Give each question a stable key, its prompt in title, and optional ready answers with distinct values and labels. Mark at most one label per question '(Recommended)'. Every question accepts custom text; omit options for a free-text question and use required:false for optional guidance. The session remains free. Answers can arrive separately; wait for status complete if you need all required answers."
          + " For other decisions, questions or checklists, use async if you can continue working. Use blocking if you need the answer to proceed. For a checklist, the person sends progress while steps are open ('Checklist progress (not finished)') and one final result when all steps are done or unable ('Checklist finished'). Either may end with a message or question. For a review, use info to share the link or ack to request acknowledgment. Use info for an FYI or result. To report a result, pass the threadID returned when you published the request. Give each new message a new requestID. Reuse it to retry the identical message.",
        input: z.toJSONSchema(agentPublishInput), options: { codemode: false },
        execute: (raw, context) => native(Effect.try({ try: () => agentPublishInput.parse(raw), catch: error => error }).pipe(
          Effect.flatMap(input => inbox.publishEffect(context.sessionID, input)),
        )).pipe(
          Effect.map(result => ({ content: JSON.stringify(result) })),
          Effect.mapError(error => new Tool.Error({ message: error instanceof Error ? error.message : String(error), error })),
        ),
      })
      editor.add({
        name: "inbox_update", description: "Edit an open inbox message that this session published. Pass its messageID and the fields to change. To replace the card, supply the complete card. When editing a checklist, keep each existing step's id to preserve its progress. To withdraw an obsolete request, set disposition to expired.",
        input: z.toJSONSchema(agentUpdateInput), options: { codemode: false },
        execute: (raw, context) => toolCall(async () => {
          const { messageID, ...patch } = agentUpdateInput.parse(raw)
          return { content: JSON.stringify(await inbox.update(context.sessionID, messageID, patch)) }
        }),
      })
    })
    yield* Effect.acquireRelease(
      Effect.sync(() => startRecovery(replies, boundary.lifetime)),
      stop => Effect.sync(stop),
    )
    // The stream consumer is interrupted before the draining finalizer above.
    // Subscribe only: goal status/manage calls can mutate native project gates.
    const notices = new GoalNotices(asyncStorage(ctx.storage), inbox, Date.now(), {
      read: readGoalAttribution(ctx),
      deliver: deliverGoalNotice(ctx),
    })
    yield* startGoalNotices(ctx.rpc(Goal.Definition).events.subscribe("changed"), notices)
    yield* startIdleHandoff(ctx)
    yield* startProviderStop(ctx, inbox)
  }),
})
