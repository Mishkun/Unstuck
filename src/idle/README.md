# Idle handoff in Unstuck

## Provider stops

The Inbox also watches for provider errors that end an execution. This listener
runs for root and child sessions at every location where the Inbox plugin is
loaded. The idle-handoff settings below do not affect it; it does not call a
classifier or send a transcript to another model.

The listener verifies the current session's **failed** outcome and matching
terminal `idle` record before publishing. OpenCode 2.4.3/2.4.6 expose the error
type as a string (`Session.StructuredError`). The allowlist follows the 2.4.6
provider-error mapper:

- `provider.quota`, `provider.rate-limit`, `provider.no-route`, `provider.auth`
- `provider.free-limit`, `provider.go-limit`, `provider.go-access`,
  `provider.chatgpt-limit`, `provider.chatgpt-workspace-limit`,
  `provider.budget-limit`, `provider.model-budget-limit`
- `provider.unknown` only for HTTP 401, 403, or 429, or an explicit subscription
  limit banner such as Claude Agent's “You've hit your 5-hour limit”.

Automatic retries that recover, user interruptions, and other errors do not
publish. The blocking decision shows the failed model and the provider message
as returned, except for sensitive text, links, paths, or oversized messages
handled by the existing privacy filter. It adds at most one short assistant
sentence or tool name from this execution. Raw HTTP responses, user messages,
reasoning, tool arguments, and tool outputs are omitted.

The existing decision composer submits a choice by its label. **Switch to …
and continue** checks the live model catalog, switches the session model, then
resumes through the ordinary Inbox reply path. The card offers up to three
enabled, tool-capable chat models from distinct alternative providers; Claude
models are offered only through `claude-agent`, with the matching tier first
when available. Catalog availability does not guarantee quota on the next
request. **Retry** resumes on the failed model; **Stop** settles the item
without waking the session. A free-text answer reaches it as an ordinary reply.

An unclaimed item expires as soon as the session starts again. If that execution
also stops on a provider error, the same item reopens at a new revision with the
latest details. A successful or non-provider terminal outcome ends the episode;
an answer settles it. A later stop after a settled episode gets a fresh item.
The `provider-stop/v1/<sessionID>` pointer is saved before publication and
reconciled when the plugin starts. The item and any pending reply action use the
Inbox's existing durable records. Recovery only checks recorded episodes; it
does not backfill old session history.

## Idle handoff

`startIdleHandoff(ctx)` runs inside the existing Effect-native inbox plugin.
There is no second plugin registration or dependency on the former standalone
checkout. The copied guard, classifier rubric and privacy filter retain their
original policy. Server subscriptions and diagnostic RPC belong to the plugin
scope; shutdown aborts and drains outstanding async guard work.

## Options

```json
{
  "package": "/absolute/path/opencode-async-inbox",
  "options": {
    "idleHandoff": true,
    "idleHandoffTrustedDirectories": ["/absolute/path/approved-project"],
    "idleHandoffAllFinals": true
  }
}
```

- `idleHandoff?: boolean` defaults to enabled. `false` disables observation,
  recovery, classification and captures. Invalid values fail closed.
- `idleHandoffTrustedDirectories?: string[]` opts directories into idle handoff,
  including classification in the default mode. Matches are exact; a parent
  directory does not authorize descendants. An explicit empty list authorizes none.
  An invalid value fails closed.
- If that list is absent, an explicitly configured string `projectRoot` opts in
  **only that exact location**. Neither an environment root nor the current-directory
  fallback grants consent. No explicit scope means no observation even when
  `idleHandoff` is omitted or true.
- `idleHandoffAllFinals?: boolean`: only literal `true` enables all-finals
  capture. It uses the same trust rules and never looks up or calls a classifier.
  When omitted, the classifier-based behavior below is the default.

## Read-only activation and diagnostics

The existing inbox registration additionally owns `idle_handoff.status`:

```ts
status({ sessionID: string, after?: string })
// -> { enabled: boolean, items: Handoff[], next?: string }
```

For HTTP clients on OpenCode 2.4.3 this is
`POST /api/rpc/idle_handoff/status`, body `{input: {sessionID, after?}}`;
select the location using the client's normal request location option (the HTTP
`location` query parameter). `enabled` reports the
exact subscription predicate for that location without any classifier call.
Pass `next` as `after` for the next page (50 records). Items contain only turn IDs,
reply/thread references, durable state and allowlisted diagnostics, no transcript.

## All-finals behavior

Each eligible successful root-session final becomes a captured `info` FYI, even
if it looks like a question. A final after an Inbox reply goes in the verified
reply thread; otherwise the capture starts a new thread. A matching FYI or
question from the same session covers the final only if posted during this
execution (and after the reply in the same thread for reply turns). Compare the
full card brief, or the body for a post without a card. Decisions, checklists
and reviews also cover their exact ask text; a bundled decision covers each
question title. Abbreviated FYI titles and paraphrases do not count. A final that
verbatim repeats a native question's prompt from this execution is skipped
(ignoring surrounding whitespace). A distinct final after the native answer
still becomes an FYI. Stopped turns and the existing privacy checks still apply.

An execution started solely by synthetic input other than a linked Inbox reply,
such as a background job or subagent notification, is not auto-captured. To
surface a result from that continuation, the agent can explicitly post an FYI
with `inbox_publish`.

## Shared capture format and default behavior

The guard never prompts the agent. When it fires, it publishes the session's
final message itself, once, in the same idle check:

- **Title**: the queue body is the first sentence of the final message as plain
  text. Leading empty lines, headings, rules and code fences are skipped;
  Markdown links, emphasis and code marks are stripped; long titles are cut at a
  word boundary to 120 characters with an ellipsis.
- **Body**: the whole final message (up to 16,000 characters) is the card brief.
- **Marker**: the card carries `origin: "capture"`. The Mac app shows a message
  bubble inside capture corners and the reader label **Captured** instead of the
  question or update mark. Agents cannot set the marker: `inbox_publish` and
  `inbox_update` use a card schema without it.
- **Default priority** keeps the classifier's decision. An uncovered human ask from a
  successful root-session turn becomes an `async` question card. A result after a
  delivered inbox reply with no same-thread publication becomes an `info` FYI card
  in each such reply thread. Replies to a captured item reach the session as any
  other inbox reply.
- **Default duplicates**: nothing is published if the agent already published an async or
  blocking request in this turn (or a same-thread update after the reply), if a
  native question covered the ask, or if the same final message was already
  captured. Publication uses the deterministic request ID
  `idle-capture:<turnID>:<threadID|ask|final>`, so retries return the same item.
- In default mode, ordinary results without a delivered inbox reply are ignored. A reply turn that
  neither reports a result nor asks stays a private `awaiting-result` record.
- Legacy automated diagnostics remain in storage but are filtered from inbox
  lists and history using their original publication identity. Records written by
  the retired corrective-prompt flow (`reminder-pending`, `reminded`, `missing`)
  are left as they are and never resumed.
- Covered/native questions, optional offers, stopped/failed/interrupted turns,
  child sessions and unrelated background notifications are left alone.

Evidence uses the original session ID throughout publication and reply
verification. Saved/admitted replies alone are not delivery evidence. Guard
intent (`publish-pending`) is durable before publication.

## Classifier and privacy

Only stateless `ctx.experimental.generate.text` is used, with exactly
`opencode-go/minimax-m3.1-flash`. The current catalog must contain that model.
There is no fallback model/provider or classifier session. Protected or oversized
text and failed evidence reads fail closed. Only filtered final visible assistant
text is sent, never user messages, reasoning, tool outputs or reply bodies.
The filter removes common paths, email addresses, URLs and fenced code; it is
not anonymization of arbitrary prose.

## Durability and limits

State uses the inbox plugin's `idle-handoff/turn/` namespace; old
`idle-handoff/notice/` pointers are reconciled on later progress. Startup only
recovers recorded turns; it never classifies a newer unreplayed user turn just because an
old record exists. Live idle/succeeded events may inspect new turns.
There is no global session scan or import of the former plugin's private storage.
Events missed while disabled or before the first durable write are not replayed.

As before, admission cannot atomically require a current turn, so there is a race
between the final evidence check and admission. Context compaction may remove
evidence; missing inputs are not guessed.

## Verification

```sh
bun test tests/idle-guard.test.ts tests/idle-options.test.ts
bun tests/idle-private.ts
IDLE_DISABLED=1 bun tests/idle-private.ts
IDLE_ALL_FINALS=1 bun tests/idle-private.ts
```

Private tests use disposable state under the checkout, a loopback classifier
registered under the exact model identity, and `sandbox-exec` blocking other
outbound network access. No real user sessions, credentials, config or paid models
are used. They verify the actual single-plugin registration, enabled/disabled
status, owner ask → one captured question with the first-sentence title and no
synthetic prompt, a reply to it reaching the session and its result captured in
the thread, agent publication and repeated capture suppressed, ordinary-result
no-op, silent missing-result state, explicit stop and exact trust scope.
The all-finals run verifies ordinary finals, identical and distinct manual
FYIs/questions (standalone and threaded), matching finals on two independent
human requests, and native-question repeats versus distinct post-answer FYIs,
with zero classifier calls.
