# Runs on servers

IntelyIDE can run an agent on a server you own, over `ssh`, instead of on your Mac. The agent's shell commands, file edits and the Claude CLI all run on the server, in the server's copy of your repositories. The permission rules stay in the IDE and judge the server's files, so an agent there is held to the same hard stops as one on your Mac (best-effort, as everywhere: see [safety.md](safety.md)). Applies to version 1.14.0.

Typical use: a build server with a lot of CPU and RAM, and a task such as "run this prompt on 3 agents on the big server and 2 on my Mac".

## Before you start

- **Key login.** `ssh <server>` must log in from a terminal without asking for a password. IntelyIDE uses the system `ssh`, so your `~/.ssh/config` (aliases, `ProxyJump`, identity files, `ssh-agent`) applies. It runs `ssh` with `BatchMode=yes`: it never shows a password prompt and never types a password for you.
- **Host key.** The server's host key must already be in your `~/.ssh/known_hosts`, in the app's own `servers_known_hosts` file (in the IDE's state folder, read first), or in the system-wide `/etc/ssh/ssh_known_hosts`. IntelyIDE never accepts an unknown key by itself: every connection runs with `StrictHostKeyChecking=yes`, `UpdateHostKeys=no`, `VerifyHostKeyDNS=no` and `CheckHostIP=no` on the command line, so a key is neither accepted on first use, nor rewritten by the server, nor vouched for by DNS, whatever your `~/.ssh/config` says. A server you already use from a terminal keeps working. For a new one, connect once from a terminal (`ssh <server>`, with `-p <port>` for a server on another port), check the fingerprint with whoever runs the server, and answer yes there. The error says which case it is: "The server's host key is not known yet" (code `host_key_unknown`) or "has changed" (code `host_key_changed`: do not connect until you know why; the hint names `ssh-keygen -R`).
- **What changes for your ssh setup.** The files are named on the command line, so (1) a per-host `UserKnownHostsFile` or `GlobalKnownHostsFile` of your config does not apply to these connections, (2) `~/.ssh/known_hosts2` is no longer read, and (3) a config that says `StrictHostKeyChecking no` or `accept-new` for the server used to let a first connection through and now fails with `host_key_unknown` until the key is in one of the three files above. IntelyIDE does not add keys by itself yet.
- **Jump hosts.** A hop that `ProxyJump` (or `ProxyCommand`) of your `~/.ssh/config` adds is a second `ssh` that the system starts with your config file only: none of the options above reach it, so it checks the jump host's key the way your config says (and cannot ask you anything, as there is no terminal). Make that deliberate: connect to the jump host once from a terminal, and give its `Host` block `StrictHostKeyChecking yes` in `~/.ssh/config`. Direct connections are not affected.
- **The server.** Linux (x86_64 or arm64) with `git`, `tar`, `curl` or `wget`, and `sha256sum`. Node.js 24 or newer is installed for you if it is missing. A Mac works as a server too when Node.js 24 is already installed there. Plan for a few hundred megabytes of free space in the home folder (Node.js and the Agent SDK).
- **Claude Code on the server.** The agent is your own Claude Code, signed in on the server. IntelyIDE can install it, but it cannot sign in for you and it never sees your credentials: run `ssh -t <server> claude` once and sign in there.
- **Your repositories on the server.** Each repository lives in its own folder below a root folder (default `~/work`), named like the folder on your Mac: `~/work/orders-api`. Clone them yourself, or let **Clone missing** do it (it clones the `origin` of your local repository with the server's own git credentials). If both copies have an `origin`, a run starts only when they name the same repository (the path `owner/repo` is compared; scheme, user name, ssh alias and `.git` do not count), so a copy of another project under the same name is not worked on. A folder name that starts with a dot (`.ssh`) is not used.

## Add a server

Open Settings > Servers and choose **Add server**.

| Field | Meaning |
|---|---|
| Name | How the server appears in New run and on its runs |
| SSH target | A host from your `~/.ssh/config`, or `user@host` |
| Port | Optional; empty uses the ssh default |
| Repository folder on the server | The root folder (default `~/work`) |
| Most agents at once | A limit for this server (1 to 64, default 4) |

Changing the SSH target or the port of a server makes it another machine: the finished runs let go of their sessions on the old one, the connection to it is closed, and the change waits until the runs there that work or wait for you are stopped. A run can never be put on the old connection under the new address.

**Test connection** looks at the server (system, Node, Claude Code, git, the IDE's agent files, the Agent SDK) and shows what is missing. The server's card shows a checklist and a status: Ready, Needs setup or Unreachable.

## Set up

**Set up** (or **Update** after you update the IDE) installs what the server needs, step by step with a live log. You choose which parts to install:

| Step | What happens on the server |
|---|---|
| Prepare | Creates `~/.intely` (mode 700) |
| Node.js | Only when no Node 24 or newer is found: downloads the official tarball from nodejs.org, checks its SHA-256 against a hash pinned in the app, unpacks it to `~/.intely/node-<version>-<os>-<arch>` |
| Agent files | Uploads the IDE's sidecar (the program that drives the agent) to `~/.intely/<app version>/resources` with `tar` over ssh |
| Agent SDK | Runs the SDK installer that is part of the upload. It downloads the pinned SDK from `registry.npmjs.org`, verifies every file against the pinned manifest and installs it into `~/.local/share/IntelyIDE/sdk` (Linux) |
| Claude Code | Only when `claude` is missing: the version the IDE pins (`sidecar/claude-pin`, one exact version and a lock file with a sha512 for every tarball) is installed with `npm ci --ignore-scripts` (no install script of any package runs) into `~/.intely/claude-<version>`; `claude --version` has to name the pinned version before `~/.intely/claude` is switched to it. Linux servers only (x86_64 and arm64, glibc and musl). On any other server, or if you want a version you chose, leave this step out and install Claude Code yourself |
| Verify | Looks at the server again and reports what is still missing |

A step that is already done is skipped, so you can run it again. When everything you asked for is installed but Claude Code is missing or not signed in, the setup still finishes; the card says what is left.

To remove what the IDE put on a server use **Uninstall** in the [Servers console](#the-servers-console), or by hand `rm -rf ~/.intely ~/.local/share/IntelyIDE` (and delete the repository folders if you want them gone).

## The Servers console

Settings > Servers console switches on a **Servers** tool window (side bar, and the command "Open the Servers console") and a **Servers** card for the Dashboard. It is off by default: while a card is on screen the IDE reads the machine over `ssh`. It shows, for every server you added:

- a state pill in words: **Ready**, **Needs setup**, **Needs sign-in** (ssh could not log in), **Host key changed**, **Host key unknown**, **Unreachable**, **Not answering**, **Switched off**;
- **CPU, memory and disk** with a sparkline of the last 60 readings (30 minutes), the load, uptime, the system, the version of the agent files (`~/.intely/current`), the Claude Code version and the runs on it;
- a table with all servers in one place, arrow keys between the cards, light and dark, English and Hungarian.

**How it reads.** One script over the shared `ssh` connection, 8 seconds at most: it only reads `/proc/stat` (twice, one second apart, for the CPU), `/proc/loadavg`, `/proc/meminfo`, `/proc/uptime`, `/proc/cpuinfo`, `df -Pk` of your home, `uname` and `/etc/os-release`, and lists `~/.intely`. No `sudo`, nothing is written. A Mac answers the disk only. The output is untrusted data: it is read line by line with a strict parser (ranges checked, control and bidi characters removed, lengths capped, anything unknown ignored), and the readings stay in memory only (60 per server; nothing is written to disk).

**When it reads.** About every 30 seconds with a random +-20 % so many servers do not tick together, **only while a card of that server is on screen** and the window is visible. After a failure the pause doubles (up to 5 minutes). It **stops completely** and waits for your click on **Try again** when ssh refused the login ("Needs sign-in"), the host key is unknown or has changed, the server stayed unreachable for four attempts in a row, or the last Test connection said so: asking again would only repeat failed logins (and could lock you out of a server with fail2ban) or hide the real problem. The decision is made in Rust, not by a timer of the page.

### Update the agent files

**Update** on a card uploads this IDE's agent files next to the old ones and switches to them in one step.

- **Idle only.** It is refused while a run of this IDE works or waits for you on the server, and while any `sidecar/index.js` process of `~/.intely` runs there (from another IDE too). The check is repeated right before the switch.
- **Versioned and side by side**: `~/.intely/<version>/resources/{sidecar,sdk-pin,claude-pin}`; `~/.intely/current` points at the version in use and `~/.intely/previous` at the one before (the rollback copy). The switch is one `rename` of a symbolic link, so a reader sees the old or the new folder, never none. Folders older than the two newest are removed.
- **No downgrade**: a version lower than `current`, or than the newest folder there, is refused. A server that has none of our files is a Set up, not an update.
- **Hashes come from the IDE.** The IDE hashes its own bundled files into a manifest (`sha256  path`), the server checks every uploaded file against it and that nothing else is in the tree (no extra file, no link) before anything moves. The plan shows the file count, the size and a plan id; Update only runs with the id you saw, so a changed file or server needs a new look.
- **Way back**: after the switch the new sidecar has to answer `--probe`; if not, `current` goes back at once. **Go back to <version>** in the dialog switches to the rollback copy later (idle only).
- The Agent SDK installer runs when the new version needs another SDK tree, and a pinned Claude Code is installed beside the old one **only** when the IDE installed that one itself (`~/.intely/claude`); your own `claude` is never touched. A failed Claude step leaves the old one and says so; the update stands.
- Progress is a step list (check, upload, verify, switch, SDK, Claude Code); a failure names the step and the server keeps the version it had. Every update and rollback is recorded in the audit chain below.

### Uninstall

**Uninstall** is plan, then confirm, then one destructive step.

1. **The plan is read-only.** It lists what exists with sizes: `~/.intely` (agent files of every version, the managed Node.js, the pinned Claude Code, shims), the installed Agent SDK (`~/.local/share/IntelyIDE`, or `~/Library/Application Support/IntelyIDE` on a Mac), and what is inside `~/.intely`. It says what stays: **your repositories and everything else in your home folder**, and Claude Code's own folder (`~/.claude`, `~/.claude.json`: its sign-in and session history) **unless you tick it**.
2. **Confirm** needs all of: the one-time **code** of that plan (valid for five minutes, one use; a new plan replaces it), **the server's name typed exactly**, a real click (the UI passes `event.isTrusted`; a script-made click is refused), no run of this IDE on the server and no agent process there, and the same folders existing as in the plan.
3. **Only the IDE's own folders can be named.** They are a closed list in the code, fixed relative names under `$HOME`; nothing a caller or the server sends can add a path. The script on the server checks that `$HOME` is the one the plan saw, a folder of this user at least two levels deep (or `/root`) without `..`, and unlinks a link instead of following it.
4. **Audit.** A `started` line is written to `servers-audit.jsonl` in the app's data folder (on your computer, never on the server) **before** anything is removed; if it cannot be written, nothing is removed. `ok` or `failed:<code>` follows. The file is a hash chain (each line holds the hash of the one before): an edit, a swapped or a removed line in the middle is detected (`intely_servers::manage::Audit::verify`), and a damaged log is not continued until it is set aside. It holds the time, the event, the server id, a short slug of what was removed and the outcome; no path of the server, no output, no name you typed.

The management functions live in `intely_servers::manage` and are **a person's click only**: a static test (`crates/servers/tests/manage_guard.rs`, modelled on the transfer guard) fails when the agent host, the agent core, the permission gate, the MCP server or the sidecar name them.

## Where the repositories are

By default a repository is looked for at `<root>/<its folder name on this Mac>`, for example `~/work/orders-api`. When your projects live elsewhere on the server, open Settings > Servers > the server > **Repositories**. Every repository of the workspace is listed with the folder where it is looked for and a badge: **default** (`<root>/<folder name>`) or **mapped** (a folder you set), and **not found** when nothing is there.

- **Change folder** sets the folder for one repository (an absolute path such as `/srv/apps/orders-api`, or one from the home folder such as `~/code/orders-api`). **Reset to default** removes it again.
- **Find on server** makes one read-only search for git repositories in the root folder, `~`, `~/projects`, `~/src`, `~/code`, `~/repos`, `/var/www`, `/srv` and `/opt` (4 levels deep; `node_modules`, `.cache`, `vendor` and `target` are skipped; it stops after about 20 seconds and reports at most 300 folders). It reads each folder's `origin` and matches it to your repositories by origin. You see what was found: one match is preselected, several matches need a choice, and a repository that was not found stays as it is. **Nothing is saved until you press Save.**

The folders are stored in the server's entry in the settings as `repoPaths`, keyed by the repository's normalized origin (`origin:owner/repo`, the same spelling-independent comparison that checks the origin of a run), or by the folder name on this Mac (`dir:orders-api`) for a repository without an origin. A run, the checks before it (the folder exists, it is a git repository, its `origin` is the same repository), the agent's working folders, the approvals and **Clone missing** all use the same resolved folder. The folder is cleaned up as text (`.`, `//` and a trailing `/` are removed) and must be at least two levels deep when absolute; the home folder, `/`, top-level folders such as `/srv`, system folders such as `/etc` and `~/.ssh`, `~/.config`, `~/.local` and `~/.intely` are refused. Before a run the server reports each folder's real location (links followed); the run works there, and the same rules apply to it, so a link to `/` or to the home folder is refused. Two repositories of one run are refused when their real folders are the same or one is inside the other.

## Start runs

In **New run**, the section **Where to run** lists This Mac and every server that is ready, each with a counter. Set 3 on the Build server and 2 on This Mac, write the prompt once, and Start: the IDE starts five separate runs one after the other. With more than one run the option **Tell each agent its number in the prompt** adds `[Agent 2 of 5, running on Build server]` in front of each prompt, so the prompt can split the work.

### Team mode: one agent leads, the others work

With more than one run, **Run 1 leads, the others work** is on by default (switch it off to keep every run independent, as before). Run 1, the lead, starts first; the others, the workers, start after it and are told the lead's run id. Every run's prompt begins with `[Agent N of M, lead|worker, running on ...]`, which is also the title the lead finds its workers by in `peer_list`.

- The **lead** plans and splits the task, hands each worker its subtask with `peer_send`, answers the workers' messages, does its own share and gives the final combined summary. It is the **only** run that may ask you (`AskUserQuestion`), so you answer each question once.
- A **worker** has no `AskUserQuestion` (removed from its tool list and refused by the sidecar gate as well). Its instructions say: do not ask the user, do not duplicate the others' work, wait for the subtask the lead sends (read-only until it arrives), and when blocked or when a decision is needed send a short message to the lead and carry on with what is not blocked.
- **Nothing is relaxed.** A worker has exactly the mode, hard stops, jail, guard, secret handling and cards of an independent run; the lead's messages grant it nothing. Messages go through the same path and admission rules as any message between your runs ([peer-runs.md](peer-runs.md)): with the default setting **Messages between my runs** a card asks once per pair, a message to a more permissive run always asks, and with the setting **Off** the runs cannot message each other (workers then record open points in their final report). A run in Automatic or Bypass cannot answer a card, so with the default setting its `peer_send` is refused; use Ask or Accept edits for team runs, or set the messages to **Allow without asking**.
- A message can only reach a run that is working: a worker that has finished its turn cannot receive a second subtask, so the lead sends each worker one complete brief.
- If the lead does not start, no worker is started. The team is remembered with each run, so a resumed worker is still a worker.


A run on a server shows the server's name next to it in the list and in the run header. Everything else (approvals, questions, notes, Stop, the transcript) works as for a local run. If the connection drops, the run ends with an error and you resume it by sending a message: Claude's session lives on the server.

**Places on a server.** A run holds a place of the server's limit while its session is open. A finished run keeps its session for follow-up messages. When the server is full, the run that has been finished the longest gives up its place (it comes back with its next message), and a finished run closes its session after ten minutes anyway, so the `claude` processes on the server do not pile up. Only runs that work or wait for you hold a place for good: a start (or a resume) is refused while all places are held by such runs.

## What works and what does not

| | On a server |
|---|---|
| Claude runs and the scripted test provider | yes |
| Permission modes, hard stops, approvals, questions, notes, Stop, resume | yes |
| The git guard (commits and pushes stay yours) | yes, uploaded per run |
| Several runs on one server, a limit per server | yes |
| MCP servers | not yet: they would start on your Mac, not there |
| Attachments (dropped or pasted files) | not yet |
| Rewind snapshots | no: a snapshot of your local repository does not describe the server's copy |
| Other providers (Codex, Gemini, ...) | no |
| The uncommitted changes of the server's working copy | yes, read-only: **Server changes** under the Changes tree (see [See what the server changed](#see-what-the-server-changed)); committing there stays on the server (**Copy SSH command**) |
| Moving uncommitted changes between this Mac and a server | yes, on a click with a confirmation: **Bring changes here** and **Send my changes there** |
| Run history of the server's sessions in the History view | no |
| Approving a request from the phone (Remote) | no: approve at the desktop |

## See what the server changed

The panel **Server changes** under the Changes tree (closed until you open it) lists a "Server: <name>" group for every repository that a run on a server works in, and for any repository of a server you add with the two drop-downs at the bottom of the panel. A group shows the branch, the changed files and the time of the last look; a click on a file opens its diff in the usual diff viewer. It is a view, not a second Changes tree: there is nothing to tick, and no stage, commit, discard or stash for a server entry. Commit on the server (**Copy SSH command**), or bring the changes here.

- **How it reads.** One bounded command over the shared ssh connection: `git --no-optional-locks -c core.fsmonitor=false -c core.hooksPath=/dev/null -c core.pager=cat status --porcelain=v2 -z --branch --untracked-files=normal`, in the folder the settings resolve for the repository (the real folder, links followed), 15 seconds at most, 500 files listed at most (the rest is counted). A diff is read per file on demand with `git diff --no-ext-diff --no-textconv --no-color`, 2 MB at most; a binary file or a secret-looking one (such as `.env`) is not shown until you ask. Nothing is written on the server. Git runs with the system configuration off and without replace refs, but **a clean/smudge filter or other driver defined in the repository's own configuration on the server still runs there** when git compares files (`--no-ext-diff` and `--no-textconv` only turn off external diff programs and text conversion). The agent on the server already runs as the same user and could do the same, so this view adds no new right, but it is not a sandbox. The output is parsed into the same records the Changes tree uses for a local repository.
- **When it reads.** Every 4 seconds while a run of that server is active in the repository; every 30 seconds otherwise; every 60 seconds after a failure; never while the panel is closed or the window is hidden. The refresh button reads at once.
- **What it says when it cannot show a list.** The server cannot be reached (the last good list stays, with the error), the folder does not exist, the folder is not a git repository, or git failed.
- In a read-only or test-jail session (`INTELY_READONLY`, `INTELY_E2E`) no connection to a server is made.

## Move changes between this Mac and a server

Two buttons in the group of a server repository, both explicit, both with a confirmation that lists the files and the counts before anything happens:

- **Bring changes here** applies the server's uncommitted changes (`git diff --binary --full-index HEAD` plus the new files that are not ignored) to your working tree.
- **Send my changes there** does the same the other way, into the server's working copy. It is refused while a run of that server works or waits for you in that repository (the agent could be writing).

What is checked first, and what happens if it is not met:

| Check | If not met |
|---|---|
| Both copies have an `origin` and it names the same repository | Nothing happens; the dialog says so |
| Both copies are on the **same commit** (the same sha) | Nothing happens. Pull or push so both sides are on the same commit, then try again; the IDE never fetches or checks out for you |
| The destination has no uncommitted change | You may tick **Apply on top**; then `git apply --check` has to accept the patch, otherwise nothing changes |
| The changes can travel | Any one change that cannot stops the whole transfer and is named: a new binary file, a new file over 1 MB, more than 200 new files, a file whose name looks like a secret (`.env`, keys), a link or a submodule, an unresolved conflict |
| The whole patch is at most 20 MB | The transfer is refused; commit and use git |
| The patch the dialog showed is the patch that is applied | The apply builds the patch again and goes ahead only when it is byte for byte the one you confirmed (its id); if the agent or you changed a file meanwhile, nothing is applied and you look again |
| The files that run or configure something on their own | The dialog highlights them and the button waits for an extra tick (below) |

**Files that need the extra tick**: environment files (`.env`, `.env.*` except `.example`, `.sample`, `.template`, and `.envrc`), editor folders (`.vscode/`, `.idea/`), `.husky/`, `.cargo/config*`, `Makefile` and `GNUmakefile`, `.npmrc`, `.pre-commit-config.yaml`, a `package.json` change that touches `preinstall`, `postinstall`, `install`, `prepare` or `prepublish`, and any file that becomes executable (mode 100755). Files that look like secrets are not carried at all. The confirmation dialog shows a diffstat (lines added and removed per file) with these files highlighted. Remember that the contents of files you have not opened travel too, and that a secret inside an ordinarily named file cannot be detected.

The patch is applied with `git apply --whitespace=nowarn` to the **working tree only**: never `--index`, never staged, never committed, pushed, fetched or checked out. Every path in the patch is validated before it is applied (on this Mac by the app, on the server by the script itself): relative, no `..`, no absolute path, nothing under `.git`, no `.gitmodules`, `.gitattributes` or `.githooks`, no new symbolic link and no submodule. Links, submodules and special files are recognised from what `git apply --summary` reads (modes are octal, so `0120000` is a link too), not from the header text; names with a trailing space or dot, a `:`, or invisible characters (zero-width, bidi, variation selectors) are refused; this Mac applies with `core.protectHFS` and `core.protectNTFS` on. Local git calls of the transfer stop after 60 seconds and keep at most about 22 MB of output. `git apply --check` has to pass, and the application is all or nothing. On this Mac the apply follows the same mutation jail as the other Git buttons (`INTELY_READONLY`, `INTELY_E2E`). **Sending and runs.** While a send is applying, the folder is locked against runs that start from this IDE (a run that starts then is refused for a moment), and the check for an active run is repeated right before the patch goes. Runs started from another IDE or from a terminal on the server are not detected, so do not send while something else is writing there. Right before an apply the app also checks that your repository is still on the same commit (and still clean unless you chose "apply on top").

Agents never trigger a transfer: it is a UI command only, and a test keeps every other part of the app from naming it.

## How it stays within the rules

- **The permission broker runs in the IDE.** It judges every tool call of a run on a server like one on your Mac: the hard stops (commit, push, `git add` of everything, secrets, protected folders), the role's deny rules and the mode. The files it needs to look at (does this symlink leave the folder, what does this glob match, what does this script contain) are the server's, so the sidecar there answers a read-only `fs/query`. If the server cannot answer in time, the decision is a denial, never an allow.
- **A git guard on the server.** Each run gets a `git` script first in its `PATH` that refuses everything but reads and `git add <file>`, like the guard on your Mac.
- **What the server sees.** The prompt, the agent's tool calls and the files the agent reads. Your login environment variables, your Keychain and your local files are not sent. The run's event log stays on your Mac (see [privacy.md](privacy.md)); Claude Code also keeps its own session files on the server, in `~/.claude`.
- **No connection under a jail.** Every command that can start `ssh` (probe, set up, repositories, find, clone, view, transfer) is refused in the read-only mode (`INTELY_READONLY`) and the test jail (`INTELY_E2E`) before any process starts. A test (`crates/servers/tests/jail_guard.rs`) fails when a new `servers_*` command neither checks the jail nor is on the short list of commands that never start `ssh`.
- **Names are checked before they reach `ssh`.** The SSH target (user and host), the root folder and the repository folders are refused when they start with `-`, contain a control character or `..`, in addition to the character set. The target is also always passed after `--`.
- **Secrets.** IntelyIDE stores no password or key for a server. `servers` in `settings.json` holds only names, ssh targets and folders. Agent, X11 and port forwarding are switched off for these connections whatever your `~/.ssh/config` says, so an agent on a server cannot use your Mac's `ssh-agent`.
- **Not covered.** Anything the agent does on the server outside the tool calls the broker sees (a script that was written and run by a program the broker does not read, a symlink the server creates between two commands of one run, another user of the same server), and everything the server's own accounts can do. Treat a server like a shared machine: give the agent a server where a mistake is cheap.

## Troubleshooting

| Message | What to do |
|---|---|
| The server's host key is not known yet | Check the fingerprint with whoever runs the server, then connect once from a terminal and accept it: `ssh <server>` |
| The server's host key has changed | Do not connect until you know why (a reinstalled server, or someone in between). Only if the change is expected, remove the old line (`ssh-keygen -R <server>`) and connect from a terminal |
| Host key verification failed | Any other host key problem (for example no key type in common): connect once from a terminal so the key is recorded: `ssh <server>` |
| Permission denied (publickey) | `ssh` needs a key or agent that logs in without a password; test with `ssh -o BatchMode=yes <server> true` |
| Could not resolve hostname / Connection timed out | Check the SSH target and your network or VPN |
| "is not set up: ... missing" when starting | Open Settings > Servers and run Set up |
| "is not on <server>: clone it there, or set the folder ..." | Clone the repository there (Repositories > Clone missing), or set the folder where it is (Repositories > Change folder, or Find on server) |
| "already runs N agents and none of them is finished" | Every place of that server is held by a run that works or waits for you; answer or stop one, or raise the limit |
| "is a different repository from the one on this Mac" | The folder on the server has another `origin`; fix it there (`git remote set-url origin ...`) or set the right folder for it (Repositories > Change folder) |
| "are both at ... on <server>" | Two repositories of one run resolve to the same folder on the server; set another folder for one of them (Repositories > Change folder) |
| An agent answers "not signed in" | `ssh -t <server> claude` and sign in |

Connections are shared through a `ControlMaster` socket in `/tmp/intely-ssh-<user>/` (a folder of yours that nobody else can enter; the IDE checks owner and mode) that closes a minute after the last use. If no such folder can be had, every call opens its own connection, which is slower.

## For contributors

- `crates/ssh_trust` (`intely-ssh-trust`) holds the SSH trust helpers shared with the MongoDB tunnel: the askpass FIFO helper, the app-owned known_hosts file, the host key scan parsing and the changed-key refusal. It starts no process and opens no connection (the OpenSSH tools run through a runner the caller supplies), and `crates/servers` still uses only the system `ssh`. `intely-mongo` re-exports it, so the tunnel behaves as before.
- The Rust crate `crates/servers` (`intely-servers`) does everything over `ssh`: validation, quoting, probe, setup, repositories, the git guard upload, and the console: `stream.rs` (a bounded, line-framed ring buffer with `since(seq)` and cancel, shared by everything that streams lines), `health.rs` (the read-only script, the strict parser, the ring of 60 samples and the polling state machine), `update.rs`, `uninstall.rs`, `audit.rs`, `claudepin.rs` and the `manage` module that the Tauri commands call. `crates/agent_host/src/remote.rs` and the remote branches of `host.rs` start and judge the runs. `sidecar/src/fsquery.ts` is the server side of `fs/query`.
- Tests run without a server: `cargo test -p intely-servers` and `cargo test -p intely-agent-host --test remote` use a fake `ssh` (set through `INTELY_SSH_BIN`, or the `Ssh` constructor) that runs the command on your machine under another `HOME`.
- A test against a real `sshd` needs a throwaway container with an ssh server: set `INTELY_TEST_SSH` to a wrapper that logs into it and run `cargo test -p intely-agent-host --test remote_real -- --ignored --nocapture`. It exercises the probe, the setup including the SDK installer on Linux, and a scripted run.
