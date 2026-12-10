# OpenCode goal fork

External OpenCode **2.4.6** goal plugin with native `/goal` behavior, exact-version setter attribution, reviewer-authored terminal outcomes, and bounded terminal-revision retention.

## Upstream source and license

Derived from `anomalyco/opencode` tag `v2.4.6`, commit `9f37636147b5426080bb14cac524cca7ca71f116`:

- `packages/core/src/plugin/goal.ts`
- `packages/core/src/plugin/goal/{continuation,judge,kickoff,reminder}.txt`
- `packages/schema/src/goal.ts`
- `LICENSE` (copied verbatim here)

The continuation, kickoff, and reminder prompts retain the upstream text. The judge prompt additionally requires a structured `outcome` for `done`, `blocked`, and `paused` verdicts. The upstream MIT license and copyright notice apply to the derived source and prompts.

Notable fork changes:

- External plugin ID `opencode.async-inbox.goal`; built-in `opencode.goal` must be disabled. Same-ID replacement is intentionally not used.
- Core-only `KV.scanAll` is replaced by public paginated `ctx.storage.scan`.
- All goal writes are serialized per target session; revision timestamps are monotonic.
- Native `opencode.goal.get` and `rpc.opencode.goal.changed` retain their exact 2.4.6 `Goal.State` payloads. Outcome and setter metadata never appear in those native payloads.
- A separate `opencode.async-inbox.goal` RPC exposes exact-version `read` and capability-protected atomic `set`.
- Reviewer `done`, `blocked`, and `paused` outcomes are persisted with their exact terminal revisions. User/system pauses may have no outcome.
- Up to **32 terminal revisions per session** are retained immutably. They remain readable after resume, clear, or replacement. Active revisions are not retained. There is no retention scan or historical-replay API.

## Contracts

Canonical definition: [`src/rpc.ts`](src/rpc.ts), export `GoalFork.Definition`.

### Native compatibility

```ts
client.rpc(Goal.Definition).get({ sessionID })
// -> Goal.State | null, exactly as native OpenCode 2.4.6

// Native event data remains { sessionID, goal } with no setter/outcome fields.
```

### Exact attribution read

```ts
client.rpc(GoalFork.Definition).read({
  sessionID,
  goalID: goal.id,
  status: goal.status,
  updatedAt: goal.updatedAt,
})
```

Returns `null` or one of:

```ts
{ kind: "tool", goal: Goal.State, setter: ToolSetter, outcome?: GoalOutcome }
{ kind: "native", goal: Goal.State, setter: null, outcome?: GoalOutcome }
{ kind: "legacy", goal: Goal.State, outcome?: GoalOutcome }
```

`GoalOutcome` is:

```ts
{
  headline: string
  verified: readonly string[]
  unconfirmed: readonly string[]
  blocking?: { criterion: string; needed: string; from: string }
}
```

Outcome strings are nonblank. `headline` is at most 2000 characters; each list has at most 40 items of at most 4000 characters; `blocking.criterion` and `needed` are at most 4000 characters, and `from` is at most 2000. Structured reviewer `blocked`/`paused` outcomes require valid `blocking` details. Missing or invalid structured outcome is stripped without changing the native verdict/reason, so readers can use compact fallback instead of turning a valid `done` into a reviewer-error pause. Native `reason` remains unmodified; readers must apply their own nonblank/length normalization rather than rejecting an event.

Read behavior:

- `active`: exact current state only; a stale active revision returns `null`.
- `paused` / `complete`: exact immutable retained record first, then exact current state only for pre-retention legacy compatibility.
- `null` or RPC failure means no attribution is available. A reader must not infer one from the objective, title, parent, or fork source.
- A publisher receiving a native event before this read becomes available must not publish or checkpoint that event. It may retain/retry the already-received event under its own bounded delivery policy; the fork does not replay history.

### Atomic cross-session set

Input:

```ts
{
  capability: string
  sessionID: string                 // target
  objective: string
  expected: GoalVersion | null      // null requires no current goal
  setter: {
    sessionID: string
    messageID: string
    toolCallID: string
  }
}
```

The method verifies the process capability, requires distinct existing target/setter sessions, rejects active/paused current goals, checks `expected` under the target lock, creates the active goal, stores attribution before native `changed`, and admits the normal kickoff. Its result is `{ kind: "tool", goal, setter }`.

**Actual trust boundary:** the capability is a random 256-bit value shared only by trusted plugin server modules in one OpenCode process through `Symbol.for("opencode.async-inbox.goal/server-capability/v1")`. It is not accepted from model input, stored in goal state, returned by `read`, or written to logs. pj supplies setter session/message/tool-call IDs from its real tool execution context; these are provenance, not independent proof of a persisted direct tool part. pj remains trusted server code for descendant authorization and augmented-objective construction. Target authorization follows only actual `parentID`; native fork ancestry neither authorizes a target nor establishes setter identity. Normal Code Mode `tools.goal.manage` therefore works without relying on a visible `goal_manage` assistant part.

The `test/helper` plugin only invokes the protected setter internally for the disposable API test; it has no capability-read endpoint and never returns the secret. **Never configure `test/helper` in production.**

## Standalone installation

The fork has its own `package-lock.json`; it does not use the inbox root's 2.4.3 dependencies. From an absolute clean checkout:

```sh
cd /absolute/path/to/integrations/goal-fork
npm ci --ignore-scripts --legacy-peer-deps --no-audit --no-fund
```

This installs the locked `@opencode/ai`, `@opencode/plugin`, `@opencode/schema`, and `@opencode/util` **2.4.6** packages. `--legacy-peer-deps` avoids installing optional TUI/Desktop peers for this server-only plugin; `--ignore-scripts` keeps installation side-effect-free beyond package extraction.

Add these entries to the applicable `opencode.json(c)` `plugins` array, preserving unrelated entries:

```jsonc
"-opencode.goal",
"/absolute/path/to/integrations/goal-fork"
```

Do not use the same ID for the fork, and do not configure the test helper. OpenCode watches configured local plugins and reloads changes; unwatched installed dependencies may require `opencode service restart` after an intentional dependency update.

Verify inventory without changing goal state:

```sh
opencode plugin list --builtin
opencode api get /api/plugin
```

Expected: `opencode.async-inbox.goal` active from the local path, and no active `opencode.goal`. The native `goal` command and `opencode.goal.get` are now supplied by the fork.

## Switching from the built-in goal plugin

OpenCode scopes plugin KV by **plugin ID**. The fork and native plugin do **not** share a namespace. There is no same-ID or public shared-namespace workaround in this design.

1. Before changing config, inspect each native goal with `/goal` or native `Goal.get` and record any objective you intend to recreate.
2. Let active work settle. For every active native goal, explicitly `/goal pause` and verify `paused`, or `/goal clear` if the goal is no longer wanted. Do not merely stop the server.
3. Switch plugins only after those goals are paused or complete and their sessions are idle.
4. The fork initially sees an empty namespace, so old native goals **disappear from the UI/native get after the switch**. Their old storage is not deleted or rewritten.
5. Recreate wanted objectives deliberately with `/goal`, or with a compatible `goal.manage` caller when tool-setter attribution is required. This is a public-API/manual migration, not a database copy. New native-command goals have `kind: "native"`; they do not inherit a historical setter.

There is no automatic objective migration and no direct DB edit, delete, or namespace copy during this procedure.

## Rollback and data visibility

1. Pause or clear every active fork goal and let affected sessions become idle. Do not roll back with running work.
2. Remove the fork path and remove `"-opencode.goal"` from config to re-enable the built-in, then verify inventory.
3. Old native goals **reappear from the old native namespace**, in the state they had before cutover (paused if the drain was followed). Fork goals disappear from native get but remain in the fork namespace and reappear if the fork is later re-enabled.
4. Native progress made only under the fork is not copied back. An old native objective/status may therefore be stale. Review every restored goal before any explicit `/goal resume`; never auto-resume after rollback. A skipped drain can leave a stale active native goal that resumes during a hot reload or is paused on the next process boot.
5. Native 2.4.6 can decode the fork's `Goal.State`-plus-metadata value if a future supported migration ever uses the same namespace, but that does not make the current separate namespaces interchangeable. Do not copy storage manually.

To discard a goal, use `/goal clear` through native APIs. Do not delete KV rows directly.

## Verification

```sh
cd /absolute/path/to/integrations/goal-fork
npm ci --ignore-scripts --legacy-peer-deps --no-audit --no-fund
npm run typecheck
npm test
bun test/isolated.ts
```

`test/isolated.ts` uses a disposable HOME/XDG profile, the installed OpenCode 2.4.6 binary, a loopback-only fake model, and temporary sessions. It verifies plugin loading, native commands, bad-capability rejection, atomic set/read, exact stale-read behavior, user and reviewer pauses, reviewer completion outcomes, unchanged native event payloads, and retained outcomes after clear/replacement. Temporary state is removed afterward; the real config, production DB, and user Inbox are untouched.
