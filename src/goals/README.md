# Native goal notices (OpenCode 2.4.6)

Sources checked: installed `@opencode/schema/dist/goal.{js,d.ts}`,
`@opencode/client/dist/promise/rpc.d.ts`, `@opencode/schema/dist/event.d.ts`,
and the canonical fork contract in `../../integrations/goal-fork/src/rpc.ts`.
Public reference: https://opencode.ai/docs/build/plugins/server and
https://opencode.ai/docs/build/plugins/rpc.

## Event and exact-version attribution

The native event remains `rpc.opencode.goal.changed`; its envelope has `id`,
`created`, optional `location`, and `data: {sessionID, goal}`. `goal` is null
or the native `Goal.State`. Its status is `active | paused | complete`. The
native event and `opencode.goal.get` do **not** contain reviewer outcome or
setter attribution.

For each new terminal transition, the listener calls the canonical
`GoalFork.Definition` RPC `opencode.async-inbox.goal.read` with:

```ts
{ sessionID, goalID: goal.id, status: goal.status, updatedAt: goal.updatedAt }
```

A non-null result exactly matches that session, goal, status and revision:

```ts
{ kind: "tool", goal, setter, outcome? }
| { kind: "native", goal, setter: null, outcome? }
| { kind: "legacy", goal, outcome? }
```

`outcome`, when supplied by the reviewer, is
`{headline, verified: string[], unconfirmed: string[], blocking?: {criterion,
needed, from}}`. The publisher validates and passes it through unchanged. It
never manufactures verified claims or substitutes title, parent, objective or
project membership for attribution.

The plugin inventory distinguishes a built-in-only location from an installed
fork. Detection matches the loaded id `opencode.async-inbox.goal`, the paired
package `opencode-async-inbox-goal-fork`, or this checkout's exact local
`integrations/goal-fork` path. The source checks also cover failed descriptors
whose plugin id could not be loaded. No fork entry selects the legacy path,
where tool-attributed goals cannot be created.

OpenCode 2.4.6 returns `rpc.unavailable` for an unregistered domain, including
transient registration races, so an RPC error never proves absence. Once the
fork is listed active, every RPC error fails closed; a failed fork or inventory
error also fails closed. A null exact-version result publishes nothing. The
listener retries the already-received event at most twice after the initial
attempt, with 50/100 ms exponential backoff **outside** the process-global
mutex. Attribution reads time out after 2 s and native delivery after 4 s, so a
hung attempt also reaches the bounded policy. This covers registration/read
races, native delivery and checkpoint writes without disproportionately
stalling unrelated sessions. Final failure
still publishes nothing and writes no checkpoint. Retries belong to the live
listener only and are never recreated on restart. Fork storage is plugin-ID
scoped: follow the fork's drain/pause and rollback instructions before resuming
goals across a cutover.

## Routing and wire card

Every new terminal root publication uses a `goal` card, including legacy:

```ts
{
  kind: "goal"
  status: "paused" | "complete"
  goalID: string
  objective: string
  reason?: string
  outcome?: GoalOutcome
  brief?: string
  evidence?: Evidence[]
}
```

Native `Goal.State.reason` is arbitrary text. A nonblank reason up to 16,000
characters is preserved raw, including internal and surrounding whitespace.
Blank reasons are omitted from the card; overlong reasons are capped at 16,000
characters with an explicit `… [reason truncated]` marker. The upstream
objective limit is 4,000 characters, safely below the card's 16,000 capacity, so
objective text needs no publisher truncation.

`brief` is optional only for this card kind. A native or legacy event without
outcome therefore uses the renderer's compact objective/reason/ID fallback; no
placeholder prose or new FYI row is created. Queue/notification text is
outcome-first: a structured item uses its bounded `outcome.headline`, while an
unstructured item uses only `Native goal paused` or `Native goal complete`.
Objective and IDs remain in card details, not the queue body. Every pause that
reaches the Inbox is **blocking**, including unstructured and legacy pauses.
Completion is **info**. Already-persisted historical rows are not rewritten.

A `tool` result never creates a human Inbox row or requires an existing Inbox
thread. The listener instead calls native `ctx.session.synthetic` for the
verified `setter.sessionID`, with `delivery: "queue"` and native default resume
behavior. Its stable message ID is:

```text
msg_ + sha256(JSON.stringify([
  "goal-transition/v1", setterSID, goalID, status, updatedAt,
]))
```

The envelope records the owner session, exact revision, setter message/tool
IDs, objective/reason and any reviewer outcome. The owning session is not
assumed to be the setter's parent or child.

Self/legacy Inbox request IDs retain native **event** identity, not just the
revision. This preserves a same-millisecond resume followed by another pause as
two transitions while identical-event retries remain idempotent.

## Suppression and lifecycle

Only events and goal timestamps newer than listener startup are eligible.
Server-restart recovery pauses are suppressed. Event IDs, goal state and
timestamps suppress duplicates and stale writes; an observed resume allows
another pause. Checkpoints are durable per session and bounded to 64 recent
event IDs. A process-global queue coordinates location/plugin instances using
the same shared storage; this is not a distributed lock across independent
servers.

Checkpoints are written only after Inbox publication or native delivery
succeeds. An ambiguous checkpoint failure can safely receive the same event
again: Inbox publication is request-ID idempotent and native synthetic delivery
uses the stable message ID above. Shutdown interrupts a blocked stream pull and
drains an admitted delivery/publication transaction.

The listener does not enumerate old goals, replay missed events, write goals,
or read/set the fork's server capability. Focused unit tests use disposable in-
memory storage and native-delivery fakes; `tests/goals/isolated.ts`
owns real disposable-service acceptance coverage.
