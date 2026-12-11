import { Rpc } from "@opencode/plugin/rpc"
import { z } from "zod"
import { dispositions, priorities } from "../inbox/model"
import { agentCardSchema, cardSchema } from "../inbox/cards"
import { checklistTarget, checklistStepUpdate, checklistView, checklistSend } from "../checklist/schema"
import { MAX_NATIVE_ITEMS, MAX_READ_ITEMS } from "../unread/service"
import { IMAGE_CAPABILITIES, imageMetadataSchema, imagesSchema } from "../replies/images"
import { bundleSend, bundleTarget, bundleView } from "../forms/bundle"
import { sessionHistoryInboxOutput } from "../inbox/session-history"

const text = z.string().min(1)
const priority = z.enum(priorities)
const disposition = z.enum(dispositions)
const paging = { limit: z.number().int().min(1).max(100).optional(), cursor: text.optional() }
export const publishInput = z.strictObject({ requestID: text, threadID: text.optional(), priority, body: text, card: cardSchema.optional() })
export const updateInput = z.strictObject({ messageID: text, expectedRevision: z.number().int().positive().optional(), body: text.optional(), priority: priority.optional(), disposition: z.literal("expired").optional(), card: cardSchema.optional() })
// Agent tools cannot mark their own posts as captured by the idle handoff.
export const agentPublishInput = publishInput.extend({ card: agentCardSchema.optional() })
export const agentUpdateInput = updateInput.extend({ card: agentCardSchema.optional() })
const message = z.object({ messageID: text, threadID: text, sessionID: text, createdAt: z.number(), priority, disposition, body: text, revision: z.number().int(), card: cardSchema.optional() })
const attribution = z.object({
  title: z.string(), projects: z.array(z.object({ path: text, name: text })),
  projectStatus: z.enum(["ok", "unavailable"]), sessionStatus: z.enum(["known", "missing", "unavailable"]),
})
const kind = z.enum(["answer","followup"])
const draft = z.object({ kind, text: z.string(), requestID: text, choice: z.string().min(1).max(100).nullable().optional(), images: imagesSchema.optional() })
const receipt = z.object({ at: z.number(), author: text })
const reply = draft.extend({ id: text, at: z.number(), author: text, wording: text, revision: z.number().int(),
  status: z.enum(["pending","admitted","undeliverable"]), deliveredAt: z.number().int().nonnegative().optional() })
const historyReply = reply.omit({ images: true }).extend({ images: z.array(imageMetadataSchema).max(4).optional(), questionBundle: z.literal(true).optional() })
const replyPreview = historyReply.pick({id:true,requestID:true,kind:true,text:true,choice:true,at:true,revision:true,status:true,deliveredAt:true,images:true,questionBundle:true})
  .extend({text:z.string().max(4096),truncated:z.boolean().optional()})
const row = message.extend(attribution.shape).extend({replyPreview:z.array(replyPreview).max(8).optional()})
const page = z.object({ items: z.array(row), next: text.optional() })
const stepIndex = z.number().int().positive()
const stepChange = z.discriminatedUnion("kind", [
  z.object({kind:z.literal("renamed"),index:stepIndex,from:text,to:text}),
  z.object({kind:z.enum(["added","removed"]),index:stepIndex,label:text}),
])
const activity = z.discriminatedUnion("type", [
  z.object({type:z.literal("reply"),reply: historyReply}),
  z.object({type:z.literal("receipt"),receipt}),
  z.object({type:z.literal("checklist_steps_updated"),at:z.number(),revision:z.number().int().positive(),changes:z.array(stepChange).optional()}),
])
const historyPage = page.extend({ items: z.array(row.extend({ activity: activity.optional() })) })
export const historyInput = z.strictObject({ ...paging, threadID: text })
const target = z.strictObject({ messageID: text })
const triageItem = z.strictObject({
  source: z.enum(["message", "native"]), id: text.max(4096),
  revision: z.number().int().positive().max(Number.MAX_SAFE_INTEGER),
})
export const InboxRpc = Rpc.define({
  id: "async_inbox",
  methods: {
    imageCapabilities: {
      input: z.strictObject({}),
      output: z.strictObject({ version: z.union([z.literal(1), z.literal(IMAGE_CAPABILITIES.version)]),
        maxImages: z.literal(IMAGE_CAPABILITIES.maxImages), maxBytes: z.literal(IMAGE_CAPABILITIES.maxBytes) }),
    },
    triageState: {
      input: z.strictObject({}),
      output: z.array(triageItem.extend({ until: z.number().int().nonnegative().nullable() })),
    },
    setTriage: {
      input: z.strictObject({ items: z.array(triageItem).max(MAX_READ_ITEMS),
        until: z.union([z.number().int().positive().max(Number.MAX_SAFE_INTEGER), z.null(), z.literal("restore")]) }),
      output: z.strictObject({}),
    },
    unreadCounts: {
      input: z.strictObject({ nativeIDs: z.array(text).max(MAX_NATIVE_ITEMS) }),
      output: z.strictObject({ blockers: z.number().int().nonnegative(), others: z.number().int().nonnegative() }),
    },
    readState: {
      input: z.strictObject({ items: z.array(z.strictObject({
        source: z.enum(["message", "native"]), id: text,
        revision: z.number().int().positive().max(Number.MAX_SAFE_INTEGER),
      }).refine(item => item.source !== "native" || item.revision === 1)).max(MAX_READ_ITEMS) }),
      output: z.array(z.strictObject({
        source: z.enum(["message", "native"]), id: text,
        revision: z.number().int().positive().max(Number.MAX_SAFE_INTEGER),
      })).max(MAX_READ_ITEMS),
    },
    markRead: {
      input: z.strictObject({ items: z.array(z.strictObject({
        source: z.enum(["message", "native"]), id: text, revision: z.number().int().positive().max(Number.MAX_SAFE_INTEGER),
      })).max(MAX_READ_ITEMS) }),
      output: z.strictObject({}),
    },
    projectRoot: { input: z.strictObject({}), output: z.object({root:text}) },
    attribution: { input: z.strictObject({sessionID:text}), output: attribution },
    publish: { input: publishInput.extend({ sessionID: text }), output: message },
    update: { input: updateInput.extend({ sessionID: text }), output: message },
    list: { input: z.strictObject({ ...paging, project: text.optional(), priority: priority.optional(), disposition: z.enum([...dispositions,"all"]).optional() }), output: page },
    history: { input: historyInput, output: historyPage },
    sessionHistoryInbox: {
      input: z.strictObject({ sessionID: text }), output: sessionHistoryInboxOutput,
      errors: { history_too_large: z.strictObject({}) },
    },
    getDraft: {input: target, output: z.object({draft:draft.nullable()})},
    saveDraft: {input: target.extend({draft}), output: z.object({})},
    // Distinct methods fail closed on old hosts instead of stripping images.
    saveImageDraft: {input: target.extend({draft}), output: z.object({})},
    replyImages: {input: target.extend(draft.shape), output: reply},
    discardDraft: {input: target, output: z.object({})},
    acknowledge: {input: target, output: receipt},
    getChecklist: {input: checklistTarget, output: checklistView},
    setChecklistStep: {input: checklistStepUpdate, output: checklistView},
    sendChecklist: {input: checklistSend, output: reply, errors: {checklist_changed:z.strictObject({})}},
    getQuestions: {input: bundleTarget, output: bundleView},
    sendQuestions: {input: bundleSend, output: reply, errors: {question_bundle_rejected:z.strictObject({})}},
    reply: {input: target.extend(draft.shape), output: reply},
  },
  events: { changed: { schema: z.object({ messageID: text }) } },
})
