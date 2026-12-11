import { appendFileSync } from "node:fs"
import { Plugin } from "@opencode/plugin/effect"
import { Rpc } from "@opencode/schema/rpc"
import { Effect } from "effect"
import { z } from "zod"
import production from "../../src/plugin/server"
import { publicationID } from "../../src/inbox/model"

export const FixtureRpc = Rpc.define({
  id: "session-history-fixture",
  events: {},

  methods: {
    seed: {input: z.object({sessionID: z.string(), otherID: z.string()}), output: z.object({})},
  },
})

export default Plugin.define({
  id: production.id,
  effect: ctx => Effect.gen(function* () {
    const meter = process.env.SESSION_HISTORY_FIXTURE_METER
    if (!meter) throw Error("Run only in the isolated history fixture")
    yield* production.effect({
      ...ctx,
      storage: {
        ...ctx.storage,
        scan: options => ctx.storage.scan(options).pipe(Effect.tap(page => Effect.sync(() => {
          if (options.prefix === "messages/") appendFileSync(meter, `${page.entries.length}\n`)
        }))),
      },
    })
    yield* ctx.rpc.register(FixtureRpc, {
      seed: ({sessionID, otherID}) => Effect.gen(function* () {
        for (let index = 0; index < 2200; index++) {
          const owner = index < 200 ? sessionID : otherID
          const publication = {requestID: `fixture-${index}`, priority: "info", body: `Inbox fixture ${index}`}
          const messageID = publicationID(owner, publication.requestID)
          yield* ctx.storage.set("messages/" + messageID, {
            ...publication, publication, messageID, sessionID: owner, threadID: messageID,
            createdAt: 1_700_000_000_000 + Math.floor(index / 3), revision: 1, disposition: "open",
          })
        }
        return {}
      }).pipe(Effect.orDie),
    }).pipe(Effect.orDie)
  }),
})
