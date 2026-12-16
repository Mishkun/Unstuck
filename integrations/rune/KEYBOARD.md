# Unstuck: screens and interactions

| Screen or state | What you can do |
|---|---|
| Titlebar and bottom legend | Switch between Inbox, Projects and Sessions, refresh the active source, use **? keys** in the bottom legend, close the resident window, quit the app. |
| Inbox queue | Browse waiting items, requests and updates; open a thread; include/exclude settled messages; archive a message or snooze the listed posts in a thread; visit the hidden list. |
| Compact queue and reader | Enter the selected reader; return to the queue. In the reader, archive/snooze just the message rather than the whole thread. |
| Thread reader and history | Read and scroll the brief and earlier replies; open the source session or its linked project; follow a Markdown link; select and copy text. |
| Question, decision, FYI and follow-up | Move between choices and select one; edit a private draft; annotate, cancel annotation, discard a draft with `Ctrl-C`; explicitly send an answer, acknowledgment or follow-up. |
| Checklist | Mark steps open, done or unable and save their notes. **Send** shares progress while any step is open. Once every step is marked, **Send** shares the final result and closes the checklist. Both include any message you type. |
| Native OpenCode question | Move between fields/options; select one or toggle multiple; type a custom answer; explicitly submit. |
| Review and evidence | Open the selected card’s link in the Browser beside the reader. Use **Open in default browser** to leave the app. |
| Changed revision, failed save/load, uncertain delivery | Adopt the new revision, retry a known failed save/load, or inspect source state. An uncertain reply must never be resent automatically. |
| Archived and snoozed | Browse hidden items, read them, restore them, or return to Inbox. |
| Snooze chooser | Move among One hour, Tomorrow and Next week; confirm or cancel. |
| Projects work list | Browse Forgotten, Active and Parked work; open the footer for Done and Dropped. Click the project status chip for work actions. **+ New** creates a project with its first linked session. |
| Project tasks and dependencies | Browse tasks, read status and dependencies, visit an owner session, or write directly to the verified captain. If there are no tasks, use **Create session** to start a conversation in this project. |
| Project sessions | Browse linked sessions. The verified captain is marked **Captain** and appears first; **Main** marks the main session separately. Write to the selected session or open its terminal. |
| Sessions | Browse recent top-level sessions across hosts, including sessions outside projects. Select a session to read its history or continue the conversation. Use Active / Settled and `⌘⇧S` to settle or restore locally. A new request on the same host brings it back. |
| Shortcut help, snooze or unsaved-edits dialog | Navigate only within the active dialog; dismiss or explicitly confirm. Closing hides the window and retains edits. Quitting with unsaved edits requires confirmation. |
| macOS status item | Open the native Inbox, refresh counts, or quit. System menu navigation is available. |

## Binding vocabulary

On a Russian keyboard layout, command letters use their QWERTY positions: `О`/`Л` for `j`/`k` and `Ctrl-Ч` for `Ctrl-X`. `Shift` plus the physical `/` key opens help. In a draft or checklist note, the same letter keys type Cyrillic.

From a sidebar row, `→`, `l`, or `Enter` focuses **thread content**. `↓`/`↑`, `j`/`k`, or `PgDn`/`PgUp` scroll it without changing the selected thread. `g`/`G` go to the top/bottom. Press `i` to edit, `l` again to reach card controls, or `←`/`h` to return to the same sidebar row.

`j`/`k` move down/up in the current list; `g`/`G` go to its first/last item. `l` enters its details or choices; `h` goes back. `Enter` activates the focused control, never implicitly sending a choice or saving a step. `Tab`/`Shift-Tab` reach individual controls. `Esc` leaves editing, cancels a prefix or dismisses the innermost overlay.

Use one letter for a frequent action in normal mode. `i` edits; `d` means **done**; `u` means unable; `-` reopens a step; `w` writes its progress. `x` archives, `b` brings back an archived/snoozed item, `z` snoozes. `o` opens the selected card’s sidekick: its last tab, or Browser if the card has a link and Terminal otherwise. `p` visits a linked project. `a` annotates, `c` cancels annotation, `=` adopts the displayed revision. `Ctrl-C` discards the current eligible reply draft, including while its editor is focused; `⌘C` still copies.

`Ctrl-X` is the OpenCode-style leader. Its bottom legend shows the available destinations and commands. `⌘1` opens Inbox (tray), `⌘2` opens Projects (folder) and `⌘3` opens Sessions (conversation bubbles), even while typing. Switch back with the same shortcuts to resume your draft. Outside editors, `1`/`2`/`3` switch to the same views; `t` shows project Tasks and `m` shows project Sessions. `r` refreshes; recovery commands are named separately. `?` shows the full keyboard reference. `⌘↩` (Cmd+Enter with no other modifiers) sends or acknowledges when ready. Ordinary letters, digits and spaces type normally in editors.

| Where | Keys to try |
|---|---|
| Sidebar width (Inbox, Projects and Sessions) | Drag the divider to resize; double-click to reset. `Tab` and `Shift-Tab` skip the divider. The app remembers your width. |
| Decision | `l` enters choices → `j/k` moves → `Enter` chooses → `⌘↩` sends when ready. |
| Checklist | `l` enters steps → `j/k` picks one → `d` done, `u` unable, `-` reopen → `i` edits its note. `⌘↩` sends progress while a step is open, or sends the final result and closes the checklist once every step is marked. |
| Native question | `l` enters its options; `Enter` selects/toggles. `i` edits a custom answer where supported. `Tab` moves between controls; `⌘↩` submits when ready. |
| Tool approval | `j/k` move between queue rows; `y` allows once; `a` arms **Always allow**, then `a` or `↩` saves the displayed rules and allows. `n` opens an optional note; `↩` rejects, `Esc` cancels. `⇧⌘↩` allows all waiting approvals once when at least two are shown. `o` opens the selected session. |
| Queue or reader | `x` on a status update archives the thread’s existing status updates; on a request it archives only that request. `z` chooses a snooze time for the listed posts in the thread (queue) or the displayed message (reader). `X` opens/closes the hidden queue, `b` restores the selected message, `H` includes/excludes settled messages. |
| Read and copy | `V` enters text selection. Use arrows to move, Shift-arrows to select, `⌘A` to select all, `⌘C` to copy, `Esc` to exit. `PgUp/PgDn` scroll the focused pane. `Tab`, then `Enter`, follows a link. |
| Thread history | `T` focuses the most recent event. `j/k` move between entries; `g/G` jump to either end. `Enter` expands a long event or reveals earlier activity. |
| Quote a selection | Select reader text, then click **Quote in reply** above the composer. Right-click or `Shift-F10` opens the same action in a menu. A quote appends to your draft; sending is still a separate action. |
| Another follow-up | After a follow-up is accepted, the same thread has a fresh reply box. `i` edits the next message and `⌘↩` sends it. An empty box cannot resend the previous message. |
| [Attach images](IMAGES.md) | From the reader, `Shift-A` opens the image picker. You can also use Tab and Enter on the paperclip button or on the remove button beside a filename. |
| Sidekick | `⌘]` moves from queue/card to Browser (when available), then Terminal. `⌘[` moves back. In the page or terminal, only these chords and `⌘W` belong to Inbox; other keys reach the guest. Returning from Projects restores the open sidekick. Its width belongs to the window; each session keeps its own tabs. |
| Recovery | `Ctrl-X r` retries a failed load or refreshes. `Ctrl-X w` retries a private draft save. `I` inspects an uncertain delivery without sending it again. |
| Project | `l` opens details; `t` Tasks, `m` Sessions. On a task, `l` goes to its session row and `o` opens the owner session externally. `h` returns one level. Use **+ New** in the catalog to create a project. |
| Project work state | `z` chooses a park date or parks until you resume. `d` settles and `x` drops after confirmation. `b` brings back parked, done, or dropped work. |
| Project overview | `j/k` reaches **Closer to** and **If not**. `Enter` opens choices, `j/k` moves, `Enter` chooses, and `Esc` cancels. |
| Project Tasks follow-up | `i` edits a draft to the captain shown next to **To**. Click **Send** or press `⌘↩` to send. The composer is available for active work when a captain can be verified. |
| Session status | In Projects → Sessions, click **Settle** or press `⇧⌘S` to move the selected session to **Settled** on this Mac. **Restore** or the same shortcut brings it back. New Inbox posts, questions and approvals restore it automatically. This does not stop the agent or settle its project. |
| Project Sessions follow-up | Choose a session with `j/k`; `i` edits a draft to that session. While editing, `Enter` inserts a newline, `⌘↩` sends, and `Esc` returns to the row. |
| Project terminal | In Tasks, `o` or `⌘]` opens the selected task’s first local claimant, or the verified local captain when selection has no local claimant, in Sessions with the terminal focused. In Sessions it opens the selected local session. The open panel keeps its width across Tasks and Sessions, including when there is no local terminal. The legend explains why a session cannot open. `⌘[` returns to the session row in split view; `⌘W` closes the sidekick. On a local task claimant or session row, `Enter` opens the session externally; `l` on a task goes to its session row. |
| Other windows | `Ctrl-X ;` opens the native status menu. Arrows, Return and Escape work in that menu. `⌘W` closes the open sidekick from either side, or hides the window if the sidekick is closed; `⌘Q` quits through the unsaved-edits guard. |

`?` (or `F1`) opens scrollable help. `j/k` scroll it, `g/G` jump to either end, `Esc` returns. An unknown key after `Ctrl-X` cancels the prefix without running its normal-mode action.
