# Graphite · Unstuck

The queue answers **“What needs me?”** The reader answers **“What can I do about it?”** Keep the queue easy to scan and give the reader enough room to act. A waiting item should still stand out when another item is selected.

## Design rules

Check every Inbox design against these rules. The rest of this guide gives implementation details.

### Content

1. **The subject is the largest thing on screen.** The command, the outcome or the question is the title. Put generic labels ("Run a shell command?", "Native goal complete:") in small text, or drop them. *Source: the goal card, the approval card.*
2. **Show each fact once.** Before adding a caption, a status line or a badge, check whether the screen already shows that fact. If it does, leave the element out. *Source: the checklist caption, the goal text repeated in the body, the keyboard icon shown at the top and at the bottom.*
3. **Put raw identifiers behind a disclosure.** Session IDs, UUIDs, message IDs and commit hashes go into a folded "Details" section. *Source: the goal card.*
4. **Each element has one clear meaning.** If you can't name an icon's meaning in two words, remove it, or replace it with the fact it stands for. *Source: the lock in the composer.*
5. **Events go into the thread history.** Put status changes and edits by the agent into the history timeline. Use no toasts and no temporary banners. *Source: "Steps were updated by the agent".*
6. **Show what a human can act on.** Give a person only what they can act on or need to know. Keep agent-to-agent traffic in the session history. *Source: agent-to-agent goal events, "Answer delivered · no result yet".*

### Structure

7. **Reuse the existing components.** A new item type uses the standard queue row: a proportional font, one line, then "+N more". A new type may differ only in its icon. *Source: the approval queue row.*
8. **One primary action per state.** The button says "Send". The app decides what that send means from the state. Never require two steps for one intent. *Source: "Send update" plus "Finish checklist", "Send reply", "Send follow-up".*
9. **Answer next to what you read.** Put the choice buttons beside the content they answer. *Source: the approval radio buttons sat 551 pt away from Send.*
10. **Show the result before the click.** When an action saves something lasting (like "Always allow"), show exactly what it saves before the click and ask for a second press. *Source: the approval chips.*
11. **Icons stand for actions.** Remove, preview and close are icons with a clear hit target, not text buttons. *Source: the attachment "Remove" button.*

### Layout and finish

12. **Every element sits on the grid.** Use one base unit, shared left edges and shared baselines. No element floats free.
13. **Use space for content.** Don't leave empty strips or wide margins. Use a small even inset around content only. Corners follow the window radius. *Source: the top strip, the reader margins, the square bottom corners.*
14. **Hints match their label.** A shortcut hint inside a button uses the label's typeface, size and baseline, in a lighter color. *Source: ⌘↩ inside Send.*
15. **The UI responds before the network.** Clear, close or mark the item at once, and confirm delivery in the background. *Source: the one-second wait after Send.*

### Process

16. **Design before code.** Review proposed layouts before implementing the selected direction.
17. **Check the app.** Compare headless application renders with the reviewed layout and run the grid check.
18. **Switch the app's theme, not the system's.** For light and dark screenshots, use the app's `--theme` flag. Never change the macOS appearance.

## Color carries meaning

Follow macOS Light, Dark and Auto. Use the paired [Graphite tokens](src/graphite.rs) for surfaces, text and controls; they are the source of truth for both palettes. Markdown, inputs, focus rings and popovers follow the same appearance. The menu-bar glyph is a monochrome AppKit template. Each terminal tab keeps its launch appearance so its existing output stays readable; notices and the paste preview follow the app appearance.

| Meaning | Treatment |
|---|---|
| Waiting for the user, or blocked on a dependency | Amber `SIGNAL`. A waiting queue row has a narrow rail and a soft glow; selecting another row leaves both in place. |
| Current row | Neutral `SELECTED` fill, thin border, legible title even after reading. Selection and waiting are independent. |
| Focus, link, or choice | Indigo `ACCENT`. Show focus immediately. Use `PRIMARY` with `ON_PRIMARY` for the enabled Send button. |
| Working, complete, or failed | Green for working dots and checks; red for an error with a plain-language recovery action. Pair color with a label or glyph. |

A filled button has no border; its label has at least 4.5:1 contrast in both themes.

## Icons and labels

**No rounded corners in icons.** Draw straight segments with sharp miter joins and flat butt caps. Check the rendered silhouette at 1× and 2×: the default stroke can round or bevel corners even on a straight path. Focus rings follow the control, not the glyph.

Use an icon for a familiar utility or a repeated type. Give it one meaning everywhere. Keep words where the user must distinguish consequences: **Send** vs **Finish checklist**, sender **Waiting** vs **Idle**, and **In inbox** vs **Archived**. The tab, section, and row should not all repeat the same noun.

| Family | Rule |
|---|---|
| Actions | Draw outlines on a 16 pt square with roughly 1 pt clear around the ink, 1.5 pt strokes and flat ends. Use a paperclip for attach, pencil for annotate/edit, tray with lid for archive, clock for snooze, outward arrow for open. Keep a ≥28 pt hit target even when the ink is small. Every icon button has a name, hover help and keyboard focus. |
| Message types and hosts | Use a diamond for a decision, bubble for a question, list for a checklist, eye for a review, and page for an update. A bubble inside capture corners marks a session's final message that Inbox published for the session (ask or update); its reader label is **Captured**. A monitor is a local host; server bays are remote. Use a 14 pt metadata slot and 1.25 pt strokes. Align marks to the vertical center of their text line; do not align their upper edges to it. Keep the remote name visible. |
| Identity | A session is an identity, not an action or a status. Its only filled pattern is a stable mirrored 5×5 mosaic: 2 pt cells, no gutters, 10 pt ink centered in the same 14 pt slot as the host. Queue and reader use the same mark. Never derive it from a session’s name or colour. |
| State and emphasis | Use secondary text colour for utilities, muted for metadata, amber for blocking, indigo for focus, green for working or done, red for an error. Fill is useful for identity and state; it is not decoration. Pair a state colour with distinct geometry or a word. Avoid multicolour emoji and mixes of heavy font glyphs and thin outlines for the same action. |
| Density | Keep the words that answer “what changed?” and “what happens if I press this?” Put the last sync time on Refresh, full native identities in hover help, and the complete shortcut list in Help. Show offline, failed, uncertain and actionable delivery states in plain text. Removing a label must not remove its accessible name or shrink its target. |

## Layout and type

- Group messages by urgency, then project. Within each urgency class, the project with the newest visible item comes first; within each project show newest first. Show thread history newest first, with older activity below. Keep queue title weight stable when receipts arrive or focus moves; the waiting rail and selected surface already carry those signals.
- Set queue frames 8 pt from the sidebar edges. Align labels, type marks and the archive control at 16 pt, titles and their session metadata at 44 pt, and counts and times 16 pt from the trailing edge.
- Dim the title and leading glyph for a read revision. Keep a blocking request’s amber rail visible until it is resolved. A newer revision uses the unread colors.
- Show source and session as stable icons in queue rows. In the reader, keep the session icon, name and host together on one line. Derive identity from IDs so renaming a session does not change its icon.
- Project counts reuse the task-list symbols for active, open and closed. Keep their columns aligned; put the count descriptions in tooltips and accessibility labels rather than a header.
- Keep routine draft saves quiet. Show attachment budget, unsaved work and actionable errors beside the composer tools as needed. Failures still need readable text and a retry action. `Ctrl-C` discards an eligible draft, while `⌘C` still copies.
- Keep an eligible Send button enabled and in its primary colors while typing and during private draft saves. Clicking Send or pressing `⌘↩` queues the latest text after any in-flight save and disables another submission until the current one resolves.
- Show checklist marks and the updated count on input. A step save must leave other steps and Send interactive. If the user sends during a save, include all edits made before Send; surface a failed save before sharing an incomplete update.
- Keep the reader, composer and controls in place when an operation completes or a connection changes. Use existing space for feedback. Verify control positions before, during and after the transition, including long error messages.
- Give a one-line update one sentence of headline. Set the rest as body text, preserving Markdown links. In history, distinguish session updates, answers, and acknowledgments by label and timestamp; fold older events and long entries without removing access to them.

- At **1080 × 760**, the 44 pt titlebar carries the window controls and tabs on the left and the thread breadcrumb, thread actions and Refresh on the right. Keep the type label, separator and status and host marks visible while the session name uses the available space. Inset the breadcrumb, reader contents and composer controls by 16 pt; keep the outer composer flush with the pane. Its rounded border supplies the seam, and the focus stroke stays inside it. Collapsed history previews use one ellipsized line. Fade the last 16 pt of the reader at the composer seam while more content remains; leave at least 20 pt below the last line when fully scrolled.
- Show `Delivered · HH:MM` under the confirmed answer or follow-up. Keep the full timestamp available in Mac hover help. An informational post with no reply has no delivery receipt. Live session status stays in the identity row.
- Below **740 pt**, show the queue or the reader. Keep its explicit way back next to the thread context and let the context use another line as needed. Pin the composer below the scroll area so Send stays reachable. **? keys** lives in the bottom keyboard legend.
- Use **SF Pro** for what people read and act on: 24 pt semibold reader titles, 20 pt pane headings, 13 pt queue titles, 14 pt body with 22 pt line height. Use **SF Mono** for facts people scan: host, age, ID and count at 11 pt; small utility labels at 10.5 pt with 0.7 pt tracking.
- Group headings and counts always use **Bitcount Grid Single 400, 15 pt**, 0.5 pt tracking and 24 pt line height, matching **WAITING FOR YOU**. Align counts on the right, reserving the same slot for the project + button in every row. Fit one row of whole circular dots (1.5 pt diameter, 3 pt pitch: skip one grid position for a visible gap at 1× and 2×) to the remaining space at the optical centre of the capitals. Change the number of dots, never the type size.
- Use one checklist surface: a progress count and strip, a row per step, and an inline note editor for the selected step. A ring, check and circle-slash distinguish open, done and unable without relying on colour. Keep **Send** on its own. Show sent updates and what the session changed in the steps in thread history. Editing the last step never sends anything.
- Put service feedback in the bottom status area, outside the scrolling content. Long notices must fit the same height as short ones; keep the recovery action and full detail accessible.

## Motion

Reveal, tab switching (the tab control and the jumps between a card and its project), keyboard navigation and focus are instant. Animate a pointer-opened snooze popover from its trigger corner (140 ms in, 100 ms out); the keyboard opens it at its final position. A confirmed delivery may fade the answered row over 160 ms and close the gap over 220 ms. Use `EASE_OUT` from the palette. With Reduce Motion, omit scale and sliding; keep the short fade.

Opening, closing or expanding the sidekick, switching guest tabs and returning focus land on the first frame. Keep the queue, reader and legend at full opacity, including when the queue folds to a rail.

## Visual references

To check a change, render the same synthetic scene in both appearances with Rune’s `--theme light` and `--theme dark`. For a live check, override appearance only for Unstuck; never change the macOS system appearance. Compare the waiting-but-unselected row, keyboard focus, enabled and disabled Send, and the compact composer. See the [fixture commands](RUNTIME.md#run-and-inspect).
