<img src="integrations/rune/assets/AppIcon.svg" alt="Unstuck tray icon" width="72" height="72">

# Unstuck for OpenCode

Your agents work in parallel. Your attention doesn’t. Unstuck gives you one queue for every OpenCode session that needs a decision. A build on your Mac and a review on your [SSH-connected machine](src/remote/README.md) land side by side. Answer either one here. The reply goes back to the session that asked.

## Clear the blocker. Get back to work.

“Which build should go to staging?” sits above the updates because an agent is waiting on you. Pick build 184, type “hold until CI passes,” or ask for the test results. No hunt for the right terminal tab.

![A session asks which build to deploy. The Inbox shows both choices and a field for a written reply.](docs/screenshots/inbox.png)

## Mark up the plan where the agent can use it

An agent sends a migration plan. Step four says “Delete the old index.” Hit the pencil on the request. With [Plannotator](https://github.com/backnotprop/plannotator) installed, the brief opens in the browser pane beside it. Select that sentence and write: **“Keep the old index until the new one passes a full read check.”**

Finish the review and the quoted passage and comment land in your reply draft. Add another note or send it straight back to the author. No copying paragraphs between windows.

![A Plannotator review open in the embedded browser beside its Inbox card.](docs/screenshots/browser.png)

## See the evidence before you answer

Open the session terminal beside its checklist. Here the agent says the tests pass. The last line of the run tells you exactly how many: 14 passed, 0 failed.

![Session terminal showing 14 passing tests beside the verification checklist.](docs/screenshots/sidekick.png)

## Agent Home: track the work behind the requests

The built-in **Projects** tab groups tasks and sessions by project. See which tasks are open, what they depend on and which session owns each one. You can follow up with the project's captain from the task list.

![Agent Home shows the tasks in a project and a composer addressed to its captain.](docs/screenshots/projects.png)

The Inbox works on its own. To use Projects with this checkout, connect an existing `pj` workspace or a [native Projects service](integrations/native-registry/README.md).

## Try it on your Mac

Build from source on macOS 14 or later. You’ll need OpenCode v2, Bun 1.3.6, Python 3.10+, the Xcode command-line tools and Rust 1.99.1. From the checkout, point setup at the directory where you run OpenCode:

```sh
scripts/setup --agent-home "/path/to/your/workspace" --app-output "$PWD/build"
```

Add the printed `plugins` entry to your [OpenCode server config](https://opencode.ai/docs/build/plugins/server#options). Start a session in the workspace, then open `build/Unstuck.app`. Try asking the agent: **“Use `inbox_publish` to ask me which build to stage.”** Send an answer from the app and watch it arrive in the session.

[Setup details](scripts/README.md#first-run) · [Idle handoff options](src/idle/README.md#options) · [Keyboard shortcuts](integrations/rune/KEYBOARD.md) · [Connect another Mac](src/remote/README.md) · [License](LICENSE)
