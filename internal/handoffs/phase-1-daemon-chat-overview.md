# Phase 1: daemon, chat and overview

Written 2026-12-22. **Approved by the user the same day,** with every recommendation below. [Part A is built](#part-a-results), and the user tried it on 2026-12-22. [Part B is built](#part-b-progress) too, and all twelve [final checks](#final-checks) pass. **Phase 1 is done:** the user confirmed on 2026-12-23 that they have used the app for real work in at least two repositories.

## Start here

Phase 1 turns the Phase 0 command-line program into a first usable app: you start Claude and Codex sessions in several repositories, see them all on one screen, and chat with each one. A background daemon owns the agents, so closing the window does not stop them.

1. Read this file. It covers how to do Phase 1.
2. Read [sente-agent-control-plane.md](sente-agent-control-plane.md) for the design, the decisions and the [Phase 0 results](sente-agent-control-plane.md#phase-0-results).
3. Stop where the steps say so. Part B does not start until the user has tried Part A.

## Decisions

The user agreed to all six on 2026-12-22.

| # | Question | Decision | Why |
|---|---|---|---|
| 1 | How should folder trust work? | Sente asks once per repository and remembers the answer. It passes trust to Codex for that session only | Otherwise Codex trusts every folder permanently without asking, and Claude's chat mode never asks at all |
| 2 | What should happen to agents that sit idle? | Stop the process after 15 minutes, unless a command is still running under it. The next prompt resumes the session | An idle Claude uses about 140 MB. Resuming passed in all three full Phase 0 runs |
| 3 | Where should worktrees go? | `~/.sente/worktrees/<repo>/<name>`, on a branch named `sente/<name>` | It keeps your repositories clean. The usual Mac app folder has a space in its path, which breaks some build tools |
| 4 | How should the UI be styled? | Tailwind CSS with our own small components, and no component library at first | It is quick to change while the design is still moving |
| 5 | Are the dependencies below approved? | Yes | Each one is listed with its use |
| 6 | May the checks run real turns on your Claude and ChatGPT plans? | Yes, with the smallest models | Most tests use recordings and cost nothing. The final checks need real agents |

## What to build

```mermaid
flowchart TB
    UI["app: React UI in Tauri"]
    CLI["sente command line"]
    D["daemon"]
    DB[("SQLite: sessions and numbered events")]
    C1["claude"]
    C2["codex app-server"]
    UI -->|"daemon protocol, user-only socket"| D
    CLI -->|"daemon protocol, user-only socket"| D
    D --> DB
    D -->|"Claude adapter"| C1
    D -->|"Codex adapter"| C2
    classDef box fill:#dbeafe,stroke:#1e3a8a,color:#000
    classDef store fill:#fef3c7,stroke:#92400e,color:#000
    class UI,CLI,D,C1,C2 box
    class DB store
```

- `crates/core`: add the daemon protocol types. Rename the `Protocol` trait to `Adapter`, because "protocol" now means the daemon's.
- `crates/daemon`: a library with sessions, storage, worktrees and the socket.
- `crates/cli`: still the `sente` program. `sente daemon run` is the daemon, so the app ships one program and the versions always match.
- `app`: a thin Tauri shell and the React UI.

### Dependencies

| Package | Use |
|---|---|
| `rusqlite` 0.44, with SQLite built in except on Windows | Storage |
| `ts-rs` 12 | Generates the TypeScript types from the Rust ones, so they cannot drift apart |
| `tauri` 2, `tauri-build` 2, `@tauri-apps/api`, `@tauri-apps/cli` | App shell. Version 3 is still an alpha |
| `react` 19, `react-dom`, `typescript`, `vite`, `@vitejs/plugin-react` | UI |
| `@types/react`, `@types/react-dom` | Types for React. Approved on 2026-12-23 |
| `react-markdown` | Agent replies. It shows any HTML in a reply as plain text |
| `remark-gfm` | Tables, task lists, strikethrough and plain web addresses in replies. Approved on 2026-12-23 |
| `tailwindcss` 4, `@tailwindcss/vite` | Styling |
| `vitest`, `@biomejs/biome` | UI tests, and linting and formatting |

Use `pnpm`, which is already installed. Ask before adding anything else.

## What was tested for this plan

Checked on 2026-12-22, with no model calls.

| Question | Result |
|---|---|
| Can an app opened from Finder find the agents? | Not with the default `PATH`. Asking the user's login shell finds both |
| Does a detached process survive the app quitting? | Yes, in one test. herdr-core's authors report that macOS can end such processes, and use `launchd` to avoid it |
| Can we tell whether Codex already trusts a folder? | Yes, with `config/read` |
| Can we trust a folder for one session only? | Yes, through `config` in `thread/start`. The user's settings file did not change |
| Does Codex keep an "untrusted" mark when we send nothing? | Yes |
| Can we see a broad rule such as allowing all of `Bash` in Claude? | Yes, with the `get_settings` request |
| Can the Windows check cover the Tauri app from this Mac? | Not without installing `llvm-rc`. Leave `app` out of it until there is CI. It still covers the other crates |
| Does SQLite pass the Windows check from this Mac? | Only if it is not built in for Windows. Use the `bundled` feature on other systems only, and settle Windows in Phase 5 |

## How it works

### Daemon protocol

One JSON message per line, over a Unix socket that only the user can open. Clients send requests and get replies. The daemon also sends events that nobody asked for.

- **First message:** `hello`, with the version, the client's name, and whether it acts for a person or for automation. Every prompt and answer is stored with that sender.
- **Overview:** a client subscribes once and gets every session, then each change.
- **One session:** a client opens it with the number of the last event it has, and gets everything after that.
- **Approvals:** clients see each option's label and send back which one was chosen. The daemon sends the agent its own answer, unchanged. The first valid answer wins, and the others are told it is resolved.
- **Hosts:** every session and path carries a host, which is always `local` for now.

### Storage

- One SQLite file and the socket live in `~/Library/Application Support/Sente/`, readable only by the user.
- **Events are numbered per session.** Pieces of streaming text are sent live but not stored, because the finished text replaces them. A client that connects in the middle of a reply gets the text so far, then the rest.
- The agent's original message is stored with each event. Remove account details first, with the code the recorder already uses, because the setup messages contain the user's email.

### Session states

| State | Meaning |
|---|---|
| Starting | The agent is not ready yet |
| Working | A turn is running |
| Needs you | An approval or question is waiting |
| Idle | Ready for a prompt. The process may be stopped to save memory |
| Usage limit | The plan has no usage left, with the reset time if we know it |
| Interrupted | The turn was cut off by the user, a crash or a restart |
| Failed | The agent stopped with an error |

A question can stay open after Codex ends its turn, so "needs you" depends on open requests and not on a running turn.

### Starting, stopping and crashing

- **Starting:** any client that finds no daemon starts one, detached from itself. A lock file allows only one. It reads the environment once from the user's login shell, with a time limit, and `environment.rs` cleans it for each agent as before.
- **Ending:** the daemon exits by itself when no client is connected and no agent process is running.
- **Updating:** if the app is newer than the running daemon, replace the daemon only when no turn is running. Otherwise ask.
- **After a crash:** a Claude that lost its daemon may still be running and writing to its session. In Phase 0 it did not exit when its input closed during a turn. The daemon therefore stores each agent's process ID and start time. On the next start it stops any that are left, marks those sessions as interrupted, and offers to resume them. It never resumes one before its old process is gone.

### Trust and permissions

- **Folder trust:** follows decision 1. If the user marked a folder as untrusted in Codex, Sente leaves that alone and says so.
- **"Allow and remember":** the label says whether it lasts for the session or permanently. Claude's suggestions name where the rule is saved. For Codex, test which of its options are permanent.
- **Broad rules:** if Claude's settings allow all of `Bash`, show a notice in the session that Manual mode will not ask about commands.

## Steps

Run `cargo test`, `cargo clippy` and the Windows check (without `app`) after each step, and the UI tests from step 8 on.

**Part A: the daemon, without a UI**

1. **Types.** Rename the adapter trait. Define the daemon protocol and generate the TypeScript types.
2. **Storage.** Sessions, numbered events, trusted folders and database upgrades.
3. **Sessions.** One task per session owns its agent. Test with a stand-in agent that replays the Phase 0 recordings, so this costs no plan usage.
4. **Starting, stopping and crashing,** as described above. Kill the daemon at bad moments in the tests.
5. **Folders and worktrees.** Trust, creating and removing worktrees. If another session is active in the folder, default to a new worktree. Never remove one with uncommitted changes without asking.
6. **Command line.** `sente ls`, and `sente chat` through the daemon.

**Stop and show the user:** two terminals connected to the same session, before building any UI.

**Part B: the app**

7. **Sketch.** A clickable mock-up of the overview and the chat. **Stop until the user is happy with it.**
8. **Shell and overview.** Every session across all repositories, those that need the user first, with the plan usage left.
9. **Chat.** Streaming text, tool calls, approvals, questions, stop and resume.
10. **New session.** Pick a repository, agent, mode and model, and the current folder or a new worktree. Ask about trust here.
11. **Close and quit.** Closing the window changes nothing for the agents. Quitting asks whether to keep running agents or stop them.
12. **Final checks and write-up.** Run the checks below with real agents and record the results in the design doc.

## Part A results

Built on 2026-12-22. Everything in steps 1 to 6 works with both real agents, and the user confirmed two terminals on one session. Tested with Claude Code 2.1.357 and Codex 0.180.0.

| Tested with real agents | Result |
|---|---|
| Two terminals on one session | Both show the same chat. An answer given in one shows in the other |
| Daemon killed during a short reply | No agent process left within 3 seconds, the session shows as interrupted, and the conversation is remembered. [Longer work takes longer](#final-checks) |
| Idle agents, with the limit set to 4 seconds | Stopped. Kept while a command it reported was still running |
| Trust | `~/.codex/config.toml` did not change |

Stand-in agents cover the rest in `crates/daemon/tests/daemon.rs`, including joining in the middle of a reply, two answers to one approval, worktrees and file permissions. Twelve faults were added on purpose, one at a time, and a test noticed each one.

**What we learned:**
- A busy Claude keeps running after its daemon dies, until its turn ends. Codex exits at once.
- The crates we use to launch agents look for them in the `PATH` of the daemon, not of the agent. The app would not have found them from Finder. Sente now looks them up itself.
- Codex counts its requests from 0 again after every restart. An old window could have answered a new approval, so Sente makes the IDs unique.
- Claude can start a turn by itself, for example when a background command ends.
- The user's Claude settings allow `Bash`, `Edit` and `Write` without limits, so Manual mode asks about very little. The notice covers commands and file changes.
- "Allow, and always allow" in Codex is permanent and applies to every project. The label says so.

**Not tested with real agents:** the full 15 minutes, a Claude approval shown in two terminals (the user's settings allow almost everything, so a question was used), and a real usage limit.

**Known limits:**
- A command that detaches itself from the agent, such as `nohup ... &`, usually keeps running when the agent is stopped. Sente does not list it.
- A reply that was still arriving when the daemon crashed is lost from Sente's history. After any other kind of stop, the part that arrived is kept.
- One prompt at a time. A prompt sent during a turn is refused, not queued.

## Part B progress

**Step 7, sketch:** the user approved the [clickable mock-up](https://claude.ai/artifact/8SVRDffAcoVWfRn1MsX3P8) (private) on 2026-12-23. It is the reference for the look of the app. Two rules came from trying it out:
- An answered request keeps its place until the pointer leaves, so that a second click cannot answer the next one.
- A session that finished while the user looked elsewhere says "New reply" until it is opened. This comes with the chat in step 9.

**Step 8, shell and overview:** built on 2026-12-23. To support it, each session in the daemon's list now carries its open approvals and questions, and one line on what the agent is doing or why it was cut off. Tools and usage windows have plain names, such as "Command" and "5 hours". This is version 2 of the daemon protocol.

| Tested | Result |
|---|---|
| App opened with only the default `PATH`, as from Finder | Its daemon found and ran both real agents |
| A real Codex approval, answered with a click in the page | Codex ran the command, and `~/.codex/config.toml` did not change |
| Daemon killed while the app was open | The app started a new one and connected again |
| Upgrade from the Part A daemon | It is left alone while a turn runs, then replaced. The old sessions are still there |
| `sente probe` | All nine checks pass for both agents |

Twenty-one faults were added on purpose, one at a time. Two went unnoticed at first, so their tests were made stricter, and now a test notices each one.

The page was clicked through in Chrome and drawn in WebKit, both connected to a real daemon. A picture of the app's own window then showed a layout fault that only WebKit has: it counts a `legend` twice when its `fieldset` is a flex item, which left an empty strip in question cards. The fix was measured in WebKit. Nobody has clicked inside the app's own window yet, because the terminal may record the screen but not send clicks.

**Step 9, chat:** built on 2026-12-23. A click on a session or on a card's title opens its chat, with the other sessions in a list beside it. In a narrow window that list is hidden, and the Sente name leads back to the overview. Two things go beyond the mock-up: open requests stay at the end of the chat instead of among the messages, and a "Jump to the end" button appears after scrolling up.

| Tested | Result |
|---|---|
| Real Claude and Codex through the page | Both ran a command, stopped during a reply and carried on. A Codex approval and a Claude question were answered in the chat. `~/.codex/config.toml` did not change |
| 300 messages while a reply streams at 100 words a second (check 11) | 60 frames a second in WebKit, and no frame took longer than 25 ms |
| Daemon killed during a reply | The chat comes back with everything but the unfinished reply, and the message being written is still there |
| Double clicks and repeated Enter on an approval | Only that one is answered. The next one waits below it |
| Text and a second request arriving while the pointer is on a card | The card does not move |
| The built page under the app's content policy | Works, without a violation. The bundled app loads it and connects |
| `sente probe claude`, because the adapter changed | All nine checks pass |

Forty-three faults were added on purpose, one at a time, including eleven from step 8. Four went unnoticed at first, and now a test notices each one.

**What we learned:**
- Drawing every piece of a fast reply can freeze the page. It now draws at most once per frame.
- After an interrupted reply, Claude's next one had the same ID in Sente, so the two could run together. The adapter counts the interrupted one now.
- Claude reports a question twice, as a tool and as a question. The adapter leaves out the tool.
- A list that grows from its end (`column-reverse`) keeps the end in view by itself. Correcting the scroll position after each change lost the end now and then.
- Agents mean their line breaks. Markdown alone shows single ones as spaces, so the chat keeps them.

**Not tested:** a click on a link in the app's own window, and a real Claude approval in the chat, because the user's settings allow every command. The probe covers that approval without the page.

**Known limit:** the unfinished reply is parsed again for every frame. At 900 words a second, a single reply of more than about 3,000 words drops below 60 frames, to about 30.

**Step 10, new session:** built on 2026-12-23. "New session" at the top opens a dialog with the repository, the agent, its model, the mode, and the folder itself or a new worktree. It suggests what the open session uses, or else the newest one. In a folder where another session is active, it suggests a worktree. An untrusted project is asked about in the dialog, and the button then says "Trust and start". The mock-up had no layout for this dialog.

To support it, the daemon lists folders and remembers the models that each agent offered when it last started. The name of a worktree is now optional. This is version 3 of the daemon protocol.

| Tested | Result |
|---|---|
| Real Claude and Codex, started from an empty Sente through the page | Both were trusted, ran, and then created a file in a new worktree and not in the folder. `~/.codex/config.toml` did not change |
| The first message, typed while the agent still starts | It is sent |
| Double clicks and repeated Enter on "Start" | One session each time |
| A refused worktree name, a missing folder, a folder outside Git, an agent that is not installed | Each is explained. After a refused name, the dialog keeps what was entered |
| Upgrade from the step 9 daemon | It is replaced, and an old chat still opens |
| The built page under the app's content policy | Works, without a violation |
| `sente probe`, because both adapters changed | All nine checks pass for both agents |

Thirty faults were added on purpose, one at a time. One went unnoticed at first, and now a test notices each one.

**Known limits:**
- An agent's models are listed once it has run with this version. Until then the dialog offers only "Default".
- The dialog does not offer the reasoning effort. The protocol has it.
- `Desktop`, `Documents` and `Downloads` are never marked as repositories in the folder list, because looking inside makes macOS ask for permission.

**Step 11, close and quit:** built on 2026-12-23. Closing the window hides the app, as ⌘H does, so the Dock or ⌘Tab brings it back with everything still in place. "Quit Sente" (⌘Q) asks what to do if an agent is working, needs the user, or left a command running. The choices are to keep the agents running, to stop them, or to cancel. If nothing is at work, or without a connection to the daemon, it quits at once.

"Quit" in the Dock and logging out do not ask, and the agents keep running. The window library offers no way to ask there without another dependency. It is also the way out if the page ever hangs. On Windows, closing the window will end the app and leave the agents running.

These ran in a copy of the real app with a stand-in agent. The copy used the real menu item through a remote control, because the terminal may not send clicks:

| Tested | Result |
|---|---|
| Close the window while an agent works | The app is hidden, and the agent and the page carry on |
| Quit and keep the agents running, during a reply | The daemon and the agent carry on, for longer than the 10 seconds after which an unused daemon ends. After reopening, the whole reply is there |
| Quit as from the Dock, during a reply | The same |
| Quit and stop the agents | The agent and the daemon end, and no new daemon starts |
| Quit with nothing at work | Ends at once, without a question |
| The same test on a build without the new menu and the hiding | It fails, as it should |

Eleven faults were added to the page on purpose, one at a time, and a test noticed each one.

**What we learned:** in WebKit, the question was only 2 pixels high at first, although Chrome drew it correctly. A form with a height of 100% is flat there if its dialog has no height of its own.

**Not tested:** closing the window in full screen, and coming back with a click in the Dock.

**Known limit:** a message that was typed but not sent is lost when quitting.

## Final checks

Step 12, on 2026-12-23, with Claude Code 2.1.357 (`haiku`) and Codex 0.180.0 (`gpt-6-luna`), on scratch data and throwaway repositories. "In the app" means a copy of the real app, started with only the environment that Finder gives. It was controlled from a script, because the terminal may not send clicks.

| # | Check | Result | How we know that it can fail |
|---|---|---|---|
| 1 | Four sessions at once, in the app | Pass. Two Claude and two Codex, two in each of two repositories | With three prompts sent, it reports that not all four work |
| 2 | Quit during all four turns and keep them running, in the app | Pass. After 24 seconds without the app, all four replies of 300 lines were complete | All four were still at work when the app quit, so the rest arrived without it |
| 3 | A second window joins during a reply | Pass for both agents. Both windows built exactly the finished text | Without what the daemon sends on joining, the text differs |
| 4 | Daemon killed during a turn | Pass once a daemon runs again. See below | The agent and its command are seen running before and just after |
| 5 | Two clients answer at the same moment | Pass, for a Codex approval and a Claude question. One wins, the other is told, and the command ran once | A second approval raises the count to two |
| 6 | A pending approval after restarting the app | Pass. It was still there, nothing had run, and a click in the app allowed it | The card is gone after the answer |
| 7 | Agents found when opened from Finder | Pass, for both | With no agent installed, the session says that it was not found |
| 8 | Trust | Pass. `~/.codex/config.toml` did not change, and an untrusted folder was refused and stayed untrusted | Phase 0, where Codex did save a folder |
| 9 | Busy folders and worktrees | Pass. The dialog chose a new worktree, and removing one with an uncommitted change was refused | A quiet folder is offered as it is, and `--discard-changes` does remove the worktree |
| 10 | Idle agents, with the real limit of 15 minutes | Pass. After 15.6 minutes, the idle Claude was gone. A Claude and a Codex that had left a command running were still there. With a limit of 4 seconds, both agents were stopped, and remembered the conversation at the next prompt | After 14.5 minutes, all three were still running |
| 11 | 300 messages while a reply streams, in the app | Pass. 60 frames a second, and none took longer than 25 ms. The agent was a stand-in | A page slowed down on purpose drops to 33 |
| 12 | Other users on the Mac | Pass, judged by the access rights. The folder, the database and the socket are open to the user only | An ordinary file is reported as open |

**A killed daemon and a busy Claude (check 4).** Codex ends at once. Claude does not notice until its turn ends: 26 seconds later for a long reply, and 44 for a command that slept for 41. The next daemon stops it. It took 2.8 seconds, the command never finished, and the conversation went on. An open app starts that daemon by itself, here within half a second. If the daemon ended less than 5 seconds after the app connected, the app offers "Try again" instead. So the gap is mostly there if the daemon is killed while the app is closed. Then Claude finishes its turn, and Sente's history does not show the end of it. A small second program that watches the daemon could close the gap.

**Not tested:** a real usage limit, logging in as another user, logging out or restarting the Mac, closing the window in full screen, returning by a click in the Dock, and a Claude approval in the app (the user's settings allow almost everything, so a Claude question was used).

## Found in real use

- **"Choose another folder" was easy to overlook** (2026-12-23). With one known repository, it was small gray text below a large gap, so the repository seemed to be fixed. It is now a normal button right below the last repository. We had only looked at the dialog with several repositories.

## Checks

For each one, first show that the check can fail. In Phase 0, two checks passed at first without testing anything.

1. Four sessions run at once: both agents, in two repositories, with two sessions in the same one.
2. Quit the app during a turn and keep the agents running. After reopening, nothing is missing.
3. A window that connects in the middle of a reply ends up with exactly the same text as one that was there from the start.
4. Kill the daemon during a turn, for each agent. No agent process is left, the session shows as interrupted, and it remembers the conversation after resuming.
5. Two clients answer the same approval. One wins and the other is told.
6. A pending approval is still there after the app restarts.
7. The app finds both agents when opened from Finder.
8. Using a trusted folder leaves `~/.codex/config.toml` unchanged, and an untrusted folder stays untrusted.
9. A second session in a busy folder defaults to a new worktree. Removing a worktree with uncommitted changes asks first.
10. An idle agent's process stops, and the next prompt carries on the conversation. One with a dev server running is left alone.
11. A chat with 300 messages streams at 60 frames a second in the real app.
12. Another user on the Mac cannot open the socket or the database.

## Not in Phase 1

- Terminals, and moving a chat to one (Phase 2).
- Diffs, commits, pull requests and notifications (Phase 3). In a Codex worktree session, the user approves commits in the chat until then.
- Sharing one Codex process between sessions. One process each is simpler, and a crash affects only one session.
- Copying ignored files such as `.env` or `node_modules` into a new worktree. Expect this to be the first thing you miss. Decide how it should work after using worktrees for a while.
- A Windows daemon. Keep the socket code in one place, so a named pipe can replace it in Phase 5.

## Risks

| Risk | What to do |
|---|---|
| macOS ends the daemon when the app quits | It did not happen in step 11. If it ever does, start the daemon through `launchd`, as herdr-core does |
| The user's shell setup is slow or prints extra text | Use a time limit and markers around the output. If it fails, say so instead of guessing |
| A new Claude Code or Codex version changes its messages | Store the version with each session, and run `sente probe` after each update |
| The usage limit state is wrong | Phase 0 never reached a limit, so the messages are untested. Show the agent's own error text |

## Done when

Every check passes on Mac, the user has used the app for real work in at least two repositories, and the design doc records the results. Then stop. Phase 2 needs its own plan and the user's go-ahead.
