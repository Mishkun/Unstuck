import { Plugin } from "@opencode/plugin/effect"
import { Effect } from "effect"
import plugin from "../../../src/plugin/server"

// Private service fixture only. Persist through the production path, but
// interrupt one call immediately before native admission and one just after.
export default Plugin.define({
  id: plugin.id,
  effect(ctx) {
    if (!process.env.HOME?.includes("/inbox-replies."))
      throw Error("Fault fixture requires the disposable replies service")
    const synthetic: typeof ctx.session.synthetic = input => {
      if (input.text.includes("BEFORE_GAP_MARK")) return Effect.die(Error("Injected pre-admission interruption"))
      return ctx.session.synthetic(input).pipe(Effect.tap(() =>
        input.text.includes("AFTER_GAP_MARK") ? Effect.die(Error("Injected post-admission interruption")) : Effect.void,
      ))
    }
    return plugin.effect({ ...ctx, session: { ...ctx.session, synthetic } })
  },
})
