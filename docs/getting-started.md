# Getting started

This guide takes you from a fresh download or clone to a first commit in a throwaway repository, and explains the run modes you will meet on the way. Applies to version 1.14.0.

IntelyIDE 1.2.0 is a stable release, but the protections are best-effort and the installed app starts in writable mode. Read the section "Read-only and writing" before you point it at a repository you care about.

## Install

There are two ways to get the app.

- **A DMG from a GitHub release (macOS 13.5 or later).** Follow [install-macos.md](install-macos.md): verify the download, drag the app to Applications, and open it through System Settings > Privacy & Security (Open Anyway on macOS 15 and later) or right-click Open (macOS 13 and 14). The page also explains which DMG matches your Mac. If no release is published yet, build from source.
- **From source.** The full prerequisites and commands are in [building.md](building.md). The short version for a development build:

```sh
pnpm install
scripts/build-dev.sh
pnpm dev:app
```

`pnpm dev:app` builds when needed and starts the app. It needs Node 24 or newer, pnpm, a Rust toolchain and Git. If `pnpm` is not found in a non-login shell, run `zsh -ilc 'pnpm dev:app'`.

## Run modes

These apply to the development launcher `pnpm dev:app` (`scripts/dev.sh`).

| Command | What happens |
|---|---|
| `pnpm dev:app` | Builds if needed and starts **read-only**. The title bar shows an orange Read-only badge. |
| `pnpm dev:app --no-build` | Starts the last build without building. |
| `INTELY_WRITABLE=1 pnpm dev:app` | Starts **writable**: commits, pushes, file saves and branch changes reach your real repositories. A banner is printed. |
| `INTELY_CLOUD=1 pnpm dev:app` | Repositories stay read-only; only the Remote relay tools in Settings are allowed to run processes and use the network. |
| `pnpm dev:app --live` | Runs `pnpm tauri dev` with Vite hot reload. Port 1420 must be free. Same safety rules. |

A DMG build is different: it is **not** started by that script, so it has no read-only start and it is writable from the first launch. See the next section.

## Read-only and writing

- **Read-only** (`pnpm dev:app` without a flag). The engine refuses every mutating Git command, file save, rename, trash, branch change, stash, rollback, Rewind, terminal and agent run, and all network access for Git. You can still browse the Changes tree, read diffs, open files, search, read the Log and blame, and change Settings. The app's own state files are still written.
- **Writing** (`INTELY_WRITABLE=1`, or any installed app). Your actions reach the repositories. Live branches (`main`, `master`, `production`, `release/*` and anything you add to a repository's live list) still need their name typed before a push.
- Agents ask for approval by default and are blocked from committing and pushing by several layers of best-effort protection. They are not a sandbox. The layers and their limits are in [safety.md](safety.md). Use writing mode on repositories you can restore.

## The Welcome screen and workspaces

A workspace is a named set of Git repositories shown together in one Changes tree.

With no workspace open the window shows the Welcome screen:

- **Recent workspaces**, each with a status. A folder that has gone shows "Folder not found" with Locate, Remove and Retry.
- **Open folder** (Cmd+O) opens one folder as a workspace.
- **New workspace** (Cmd+Alt+N) creates a named workspace and lets you add repositories.
- **Scan a folder** finds Git repositories below a folder you choose.
- You can also drag a folder onto the window.

The title-bar switcher (Cmd+Alt+O) switches workspaces, opens Manage workspaces (rename, recolour, duplicate, reorder, remove) and closes the current workspace. Switching asks first when something is running (agents, dev servers, checks, terminals, unsaved files). Each workspace remembers its open files, left tool window and commit draft.

## Your first commit, in a throwaway repository

Do this once before you open anything valuable. It uses a local repository that has no remote, so nothing can be pushed anywhere.

1. Create a scratch repository:

```sh
mkdir -p /tmp/intely-first && cd /tmp/intely-first
git init -q
git config user.name "Test User"
git config user.email "test@example.com"
printf 'hello\n' > hello.txt
git add hello.txt && git commit -q -m "initial"
printf 'hello again\n' >> hello.txt
printf 'new file\n' > notes.txt
```

2. Start the app **writable**, because a commit is a write: `INTELY_WRITABLE=1 pnpm dev:app`. In a read-only start the commit is refused with a `readOnly` message, which is the expected behaviour and a good way to see the protection work.
3. On Welcome choose Open folder (Cmd+O) and pick `/tmp/intely-first`.
4. The Changes tree shows `hello.txt` as modified and `notes.txt` as untracked. Tick the files you want, type a message, and press Commit (Cmd+Enter).
5. Open the Log to see the new commit. There is no remote, so Push has nothing to push to.

When you are done, delete the folder: `rm -rf /tmp/intely-first`.

## Agent features: Node, Claude Code and the Agent SDK

The Git features work without any of this. Agent runs with Claude need three things on your Mac. IntelyIDE bundles and distributes none of them; the agent sidecar that drives them ships inside the app:

1. **Node.js 24 or newer**, because the agent sidecar runs on it.
2. **Claude Code** (the `claude` command-line tool), installed and logged in by you. IntelyIDE drives your own installation; it does not proxy or replace it.
3. **The Claude Agent SDK**, which is Anthropic software under Anthropic's terms.
   - **From source**, `pnpm install` fetches the SDK as a development dependency of the sidecar. Nothing more is needed.
   - **In a DMG build**, the first Claude run stops with `sdk_missing: ... is not installed`. Click **Install it now** on that message (or in Settings > AI > Claude): it first shows what would be downloaded, and installs it after your second click. The same can be done in a terminal: `node '/Applications/IntelyIDE.app/Contents/Resources/sidecar/sdk-install.js' --plan` only lists what would be downloaded, and the same command with `--yes` downloads the pinned packages from registry.npmjs.org and nothing else, checks every hash and the whole file tree against the checksum list shipped with the app, and installs them into `~/Library/Application Support/IntelyIDE/sdk` (a private folder, mode 0700). It needs Node.js 24 or newer (Node 25 included: there the installer asks Node's permission model for the network, which older versions do not have) and a network connection once, and it does not use npm or run any script of the packages. Nothing is installed without your click. An update of the app can need other SDK files than the ones on your computer: the app checks that once after an update and offers the same button. A tree that differs from the list is refused rather than repaired. After it finishes, start the run again.

The 0.1.0 pre-release disk image did not contain the agent sidecar; the disk images since 1.1.0 contain it, so agent runs work from the installed app once the three things above are set up.

## Trying an agent safely

Start with the same throwaway repository. Before an agent run starts, the IDE takes a Rewind snapshot of every repository the run touches; if a repository cannot be snapshotted, the run does not start unless you tick "Run without a safety net" for that single run. The snapshot reads only the files that changed since git last looked (it works on a copy of your index) and the repositories of a run are snapshotted together, but the start of the agent still takes a while on a busy Mac; if the start has not finished after about half a second, the New run window closes and the run opens as a "Starting" card that counts the seconds, becomes the run itself when it is ready, and keeps the reason (with **Edit and retry**) if the start is refused. Rewind restores tracked and untracked files that are not ignored; files outside the repositories and ignored files are not covered. Read [safety.md](safety.md) before you run an agent on a real repository.

## Working in an agent run

- **Permission modes.** The chip under the message field shows and changes the mode. *Plan* is read-only: the agent explores and ends with a plan you approve or send back with a note. *Ask* asks before every edit and command. *Edit automatically* edits files in your repositories and runs read-only commands that stay inside them without asking, and asks before anything else. *Automatic* works without asking inside the run's folders and refuses what it cannot check in advance. *Bypass* has no prompts at all and needs a typed confirmation. The hard stops (commit, push, protected paths) apply in every mode.
- **Approving a plan.** A plan card offers the modes to continue in. "Request changes" sends your text back to the model and the run stays in Plan. Stop works at every point, also while a card is open.
- **The `/` menu.** Type `/` in the message box. `/mcp` shows the MCP servers of the run, `/agents` opens the roles in Settings and `/mode` changes the permission mode. Once a run has started, the commands and skills your own Claude Code installation reports (for example `/compact`, `/context`, `/cost`, `/review`, `/init`) appear in the same menu.
- **Claude accounts.** With more than one Claude account (Settings > Claude accounts), New run lets you choose which one a run works with, and each project can have its own (see [Several Claude accounts](accounts.md)).
- **MCP servers.** A chip under the message field (`MCP 2/3`) shows how many of the run's servers are connected. Its popover lists each server with its state, tool count and last error, refreshes the live status and links to Settings > MCP servers, where servers are added, tested and given per-tool rules.
- **Adding an MCP server from the catalog.** Settings > MCP servers > "Add from the catalog..." lists fifteen servers by what they are for: GitHub (read-only address), Chrome DevTools and Playwright for the browser, Mobile MCP and XcodeBuildMCP for phones and Xcode builds, Context7, Notion and Figma for docs, notes and designs, MongoDB (read-only mode), Brave Search, Exa, Tavily, Perplexity and Firecrawl for the web, and Sequential Thinking. Each row shows the exact line it would run and the variables it asks for. Choosing one opens the editor with everything filled in; a token or key is typed into a secret field and kept in the Keychain. Nothing is saved or started until you save it and confirm what it runs. Versions are pinned: to update one, change the version in its arguments. The list is `ui/src/modules/mcp/catalog.json`; `node scripts/mcp/catalog-smoke.mjs` starts every program with made-up secrets and checks that it answers the MCP handshake and lists its tools, and `--latest` shows which pins are behind the registry.
- **Scripts: favorites and Re-run.** In the Run panel, star a script to pin it to a Favorites group at the top of that repository's list (kept per repository). A script that has stopped shows Re-run in its row and in the log bar; a running one has Restart. The command palette offers "Re-run the last script" and a "Run ..." command for each favorite of the repositories you have opened in the panel this session.
- **Your own rules.** The `CLAUDE.md` of your Claude folder (`~/.claude/CLAUDE.md`) and the `CLAUDE.md` files of the run's repositories are added to every Claude run, so your instructions apply there too. Switch the first one off in Settings > Roles ("Include my global CLAUDE.md in agent runs"). The global file is read-only to the IDE; all of them are size-capped. The Project notes panel shows exactly which files a run gets and edits the `CLAUDE.md` of a repository ([project-notes.md](project-notes.md)).
- **Step limit.** When a run reaches its step limit the transcript says so and offers a Continue button.
- **The conversation.** Your messages are bubbles on the right; the agent answers on the left under its avatar, with its name and the time, and its tool calls and requests line up under it. Point at a message to copy it. While the agent works and nothing streams, three dots (or "Waiting for you") show under the conversation.
- **Registration.** The first start offers to register this computer with the IntelyIDE registry (your name and email address, the details of the computer, and an optional newsletter; the screen lists exactly what is stored). "Not now" sends nothing and the screen does not come back by itself. Settings > Account & data shows what is stored, turns the newsletter on or off and deletes it. See [privacy.md](privacy.md).
- **What's new.** After an update the app opens a What's new window once, with what came in and what was fixed since the version you had (up to the last four releases, in English or Hungarian). It never opens on a first start, and the command "What's new" opens it again at any time. It is written by hand and shipped inside the app; it asks nothing from the network.
- **Finished runs.** Ready for review and Done show the newest five runs as one line each; **Show n more** opens the rest and the arrow beside a group's name folds it. The **x** on a finished run (or the Delete key) closes it, and the **x** beside a group closes every run in it, with an Undo. Closing only hides the run from the list: **Closed (n)** at the bottom shows them again and **Reopen** puts one back. A run that works or waits for you is never hidden, and a closed run that works again comes back by itself.
- **Run panes.** To watch several runs at once, use the layout switcher at the top of the Agent tab: one pane, two or three side by side, two or three stacked, or a 2x2 grid. Each pane is the same run view as the single one (transcript, requests, message box) under a slim header with the run's state and title. Click a run in the list to put it in the focused pane (a run that is already shown just takes the focus), or drag it from the list onto a pane. Drag a pane's header onto another pane to swap the two, drag the dividers to resize (double click or Enter on a divider evens them out; the arrow keys move it, Shift for bigger steps), or use the pane's ... menu: Move left, right, up or down, and Empty this pane. The command "Focus next pane" in the palette moves the focus from the keyboard. The focused pane is the selected run, so Stop, the Inspector and "next request" act on it. The layout, the runs in the panes and the divider positions are remembered per workspace, and a run that no longer exists leaves its pane. Below about 900 px of window width only one pane is shown, and a layout with more columns than the middle of the window can hold shows fewer; the saved layout comes back when there is room. The single pane is the default.
- **Notes to a working agent.** While a run works you do not have to stop it to add something. In the message box, "Add note" (or ⌘⏎) sends your text to the lead; a subagent that is running has its own small field under its card. The agent reads the note together with its next tool call, so it can take a moment. The transcript shows each note as *Queued*, *Delivered* or *Not delivered* (the subagent had already finished, or the turn ended first), and a note the turn outlived can be sent as a message of its own. A note is plain text from you: it never approves anything and never lifts a refusal of the policy. Only Claude runs take notes today; other providers say so.
- **Usage.** The bottom bar shows how much of the weekly limit of your Claude plan is used ("Weekly", and the week of a single model class such as "Fable" when your plan reports one); a click lists every window with its reset time, and Settings > Usage switches the items off (see [Token saver](token-saver.md)). The command "Open Usage" (also under Settings > Usage) opens a view with the plan limits of your Claude subscription (how much of the 5-hour session and the 7-day week is used, and when each starts over), the tokens and the API-equivalent cost of today, the last 7 and 30 days and of all time, a bar chart of the last 30 days, a year grid in which a day is darker the more it used, the busiest days, the models, and the usage by hour of the day and by weekday. Switch between tokens and cost at the top. Only the runs the IDE started are counted (from its own run logs); on a subscription the cost is an estimate of what the same tokens would cost through the API, not a bill. The plan limits come from asking your Claude Code for a moment (no model call) and show only for a signed-in subscription.
- **IntelyFIX (Sentry issues).** Settings > Sentry takes your Sentry address (`https://sentry.io` by default), the organization and a personal token with the scopes `org:read`, `project:read`, `event:read`, `event:write`, `member:read` and, to offer teams in the assign menu, `team:read`; the token is kept in your Keychain and is only ever sent to the address it was entered for (saving another address removes it, so enter it again). Nothing is asked of Sentry before that. The command "Open IntelyFIX" then lists the issues with a search (Sentry's own query words work), a status, a period, a sort, an assignee (anyone, unassigned, mine) and a project filter, the number of events and users, what Sentry says about each (new, regressed, escalating, high priority) and when it was last seen. An issue opens with its newest event: the stack with the source lines around the failing call, the tags and the steps before it. **Fix with IntelyFIX** is one click, on the row or in the detail: it assigns the issue (to you, to nobody, or to the person or team of Settings > IntelyFIX), works out the repository (Settings > IntelyFIX maps a Sentry project to a repository, with the repositories that may change with it, such as the backend of a front end; without a mapping it takes the only repository, or the one named like the project), builds the prompt (the stack with the code around the two innermost frames, the steps before it, how often and since when, the release, a hint for the kind of app, and the rules of the work; you can write your own template with placeholders), starts a run and links it to the issue. The row shows "Fixing", then "Fix ready" or "Needs triage", and the detail lists the runs with a way into each. When the run is done a notice offers "Mark as resolved" (or "Resolve in the next release" from the menu of the button), and when the agent says it could not fix the issue safely it offers the run instead. Whatever needs a decision (no repository could be told, the host refuses the start, or you chose "Fix, review the prompt first..." or set Settings > IntelyFIX to review) opens the New run dialog filled in, with the reason. "Copy the prompt" puts the prompt on the clipboard to use anywhere else. The agent edits files and is told not to commit or push; the hard stops keep it from doing so: you read the change in the Changes tree and commit it yourself. Nothing changes at Sentry except by your click.
- **DeepPattern.** Settings > Integrations > DeepPattern walks through DeepPattern's Decision Engine, a hosted second-opinion service (a panel of models reviews your code, plans or ideas) that is available by invitation. 1. **Install** runs its own installer in a terminal (it needs Git). 2. **Activate** runs the installer's activation step: the endpoint and the activation key from your DeepPattern administrator are typed into the installer's own masked window, never into IntelyIDE. 3. **Check** runs the engine's own Doctor and shows what it says. 4. **Add it to your agents**: runs of IntelyIDE do not read your global Claude settings, so in Settings > MCP servers use Import from Claude Code, choose `~/.claude.json` (the installer wrote its entry there), pick the DeepPattern entry, confirm it and switch it on. 5. **Audit my changes** (also in the command palette) opens the New run window with a prompt that reads your uncommitted changes and sends them to DeepPattern through its MCP tools; nothing is edited.

## Where to go next

- [faq.md](faq.md): troubleshooting, logs, resetting state, uninstall and reporting bugs.
- [architecture.md](architecture.md): how the pieces fit together.
- [privacy.md](privacy.md): what is stored, where, and what leaves your machine.
- [i18n.md](i18n.md): changing the interface language.
- [README.md](README.md): the index of all documents.
