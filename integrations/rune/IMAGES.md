# Reply images

The native reply composer offers **Attach images**, a macOS file chooser.
Click an attached filename to preview its private snapshot; **Remove** excludes
it from the next save and Send. Selecting images saves a private draft, not a
reply. Draft restore includes image bytes, even if the original file was moved
or deleted. An image without text is a valid reply or follow-up.

Supported input: PNG, JPEG and WebP; up to four files, **2 MiB total**.
The bridge checks absolute regular-file paths, refuses symlinks, validates
extension/MIME/signature and base64, and bounds the complete image payload.
The service repeats type/size checks on saves and submissions. Native structured
question forms, checklist-summary submissions and acknowledgment receipts do not
accept image attachments.

Images travel as bytes through source-qualified draft/reply RPCs. No path on the
client machine is passed to the owner. The receiving service uses OpenCode's
`session.prompt` with inline image `files`, queue delivery and a stable message
ID. This delivers actual image parts to the owner's model, including over the
SSH federation transport. Text-only replies retain synthetic delivery.
Version 2 accepts U+FFFC placeholders in draft text, with one distinct `id`
per image in encounter order. The receiver substitutes numbered references
and sends the image parts in that order. Public Inbox history keeps the
anchored text and image metadata (`id`, `name`, `mime`, `size`), without base64.
Legacy drafts without IDs retain name/MIME metadata and trailing images.
The owner transcript retains the delivered image; previews and saved drafts stay
private until Send.

## Upgrade

- Rebuild/package the native app: the picker adds `ImagePicker.swift` to the
  existing Swift static library and its Rust FFI boundary.
- Update the checkout used by the app's Bun bridge.
- Update the Inbox service plugin **on each source host**.
  Apply/reload that plugin using the normal configuration workflow.
- Probe support without writing a draft or reply:
  `POST /api/rpc/async_inbox/imageCapabilities` with `{"input":{}}`, using the
  source's authenticated client and location. Version 2 responds with
  `{"output":{"version":2,"maxImages":4,"maxBytes":2097152}}`.
- Inline attachments require version 2. Version 1 accepts legacy unanchored
  images; hosts without image support fail the check before image mutation.
  Separate `saveImageDraft` and `replyImages` RPCs also prevent an old plugin
  silently stripping images after a plugin-version change. Text replies remain
  usable on older sources.

## Checks

`zsh tests/replies/images-smoke.zsh` starts a disposable OpenCode service
with a loopback fake vision model. It checks private save/restore, removal,
attachment-only delivery, numbered references and exact PNG order with duplicate
names, structured history, request-ID deduplication
and later image-only follow-ups over both the local client and the real
Python SSH-transport protocol (a local subprocess, not a live remote host).
No user sessions or private images are used.

Unit/bridge tests cover validation and fail-closed old-host behavior. Rune
headless tests exercise restored images, removal controls at wide and compact
sizes, attachment-only eligibility and clearing after follow-up/discard.
A live AppKit test using the production picker accepted one synthetic PNG
and returned exactly its path; cancelling the next chooser returned no paths.
