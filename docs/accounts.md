# Several Claude accounts

If you have more than one Claude account, for example your own and your company's, IntelyIDE can keep them side by side and let you choose one for each run.

## Adding an account

1. Open Settings > Claude accounts and press Add account. Give it a name ("Work") and a colour.
2. A terminal tab opens with the sign-in of Claude Code itself (`claude auth login`). It opens Anthropic's page in your browser: choose the right account there. If your browser is already signed in to another account, sign out of it on that page first.
3. When the program ends, IntelyIDE asks Claude Code whether the sign-in worked and says so.

The login you already had is called "This computer's login". It stays as it is, and every run that names no account works with it. If you add no account, nothing changes.

## Choosing one

- **New run** shows "Claude account" once there is a second one. It is offered for Claude runs on this computer. A run on a server works with the login of that server, and other providers have their own logins.
- **The badge** with the account's colour and name is under the message field, and its colour is on the run in the list (the name shows when you point at it). A run without one works with this computer's login.
- **The bottom bar** shows the plan of the account the open run works with. The Usage view and the Dashboard are about this computer's login.

Queued tasks, loops and quick actions start with this computer's login.

## Going on with another account

A run keeps its account for good, because Claude Code stores the conversation with the account. To go on with another one, use "Continue in a fresh run" (see [Token saver](token-saver.md)) and choose the other account in the window that opens. The new run gets the task, the summary and the list of changed files.

IntelyIDE never moves a run to another account by itself, also not when a limit is reached. Use accounts that are yours, and follow the terms of the provider: do not share a login, and do not use accounts to get around limits.

## What is stored where

- Each account has a folder of its own in IntelyIDE's state folder (`accounts/<id>`). Claude Code gets it as `CLAUDE_CONFIG_DIR`, the way its documentation describes for a work and a personal account.
- **The login belongs to Claude Code.** On macOS it is in the Keychain, one entry per folder; on Windows and Linux it is in a file in the folder. IntelyIDE does not read it, and takes only two facts from Claude Code: whether the account is signed in, and the name of the plan.
- Agents cannot read these folders: the state folder is on the never-read list (see [Safety](safety.md)). This includes Claude's own memory notes of a project while a run works with another account.
- Your global `CLAUDE.md` still comes from your own Claude folder, for every account (see [Project notes](project-notes.md)).

## Removing an account

Remove signs the account out on this computer first and then deletes its folder, with the conversations Claude Code keeps there. If signing out fails, nothing is deleted. The runs stay in the list and can be read, but not continued. Your account at Anthropic is not touched.

A run of another account cannot be forked yet.
