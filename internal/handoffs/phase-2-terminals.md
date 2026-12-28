# Phase 2: terminals

Written and approved by the user on 2026-12-23, with all eight [recommendations](#decisions). **Done on 2026-12-24:** all nine steps are built, all [final checks](#step-9-results) pass, and the user has tried every part.

## Start here

Phase 2 adds the agents' own terminal interface to Sente. You can start Claude or Codex in a terminal, or move an existing chat to one. Terminal sessions sit in the same overview as the chats, and show there when they need you.

1. Read this file. It covers how to do Phase 2.
2. Read [sente-agent-control-plane.md](sente-agent-control-plane.md) for the design, mainly "Terminal mode" and "Opening a chat in the terminal", and the [Phase 0 results](sente-agent-control-plane.md#terminals) for terminals.
3. Stop where the steps say so. Part B does not start until the user has tried Part A.

Already decided, and not open again: both chat and terminal modes, moving only from chat to terminal, xterm.js in WebGL mode, and one protocol for every client.

## Decisions

| # | Question | Recommendation | Why |
|---|---|---|---|
| 1 | What should run the terminals? | herdr-core (`hc`), used from one module only, so that it can be replaced | It already repaints a terminal when you come back, settles its size between several viewers, reads the agents' status, and keeps terminals alive when our daemon ends. With `portable-pty` we would write all of that, and every daemon update would end the terminals. The risk is its age: version 0.1.23, first published in October, with an API marked as preview |
| 2 | Which copy of herdr-core? | The one you have installed, as with `claude` and `codex`. Sente checks its version and features, and says so if it does not fit. Include a fixed copy in the app before anyone else uses Sente | Nothing to package or sign now. The price is that `hc update` can change it under us, so a new `sente probe terminals` checks it |
| 3 | What happens to a chat that moves? | It stays one session. The terminal becomes its main view, and the chat so far can still be read | One row in the overview, and one owner for the worktree |
| 4 | Can a new session start in a terminal? | Yes. "New session" gets a choice between chat and terminal, and starts with chat | Otherwise you would have to start a chat only to move it |
| 5 | Plain shell terminals too, for example for a dev server? | Not in Phase 2 | The same parts would carry it, so it is cheap to add later. It needs its own decisions, such as where such a terminal belongs and when it ends |
| 6 | Should idle terminals be stopped after 15 minutes, like idle chats? | No. A terminal runs until you or its program ends it | Restarting a chat's agent is invisible. A terminal would visibly close, with whatever you had typed. An idle Claude uses about 140 MB |
| 7 | Which new dependencies? | The four packages below for the page, none for Rust. One was added later, see below | Each is listed with its use |
| 8 | May the checks run real turns on the user's Claude and ChatGPT plans? | Yes, short ones with the smallest models, as in Phase 1 | Status, moving and resuming need real agents |

### Dependencies

| Package | Use |
|---|---|
| `@xterm/xterm` 6.0 | The terminal |
| `@xterm/addon-webgl` 0.19 | Drawing it. In Phase 0, only WebGL was fast enough |
| `@xterm/addon-fit` 0.11 | Rows and columns for the space there is |
| `@xterm/addon-unicode11` 0.9 | Emoji widths that match herdr-core's |

Added on 2026-12-24 with the user's approval: the Rust crate `objc2-foundation`, for one Mac setting that makes held keys repeat. Tauri already includes it, so nothing new is downloaded.

Ask before adding anything else. The module that talks to herdr-core is ours, because its protocol is small: JSON messages and frames with a 9-byte header.

## What was tested for this plan

Checked on 2026-12-23 with herdr-core 0.1.23, Claude Code 2.1.357, Codex 0.180.0 and Tauri 2.13.1, in a separate herdr-core session. No message was sent to a model.

| Question | Result |
|---|---|
| Can the app move terminal output to the page fast enough? | Yes. As raw bytes through a Tauri channel, 187 MB a second in pieces of 64 KB, and 36 MB in pieces of 16 KB. A key press and its echo take under 1 ms within the app |
| Can the page slow the sender down? | Yes. The sender waited until the page had confirmed what it received |
| Can Sente know a Codex session's ID from the start? | Yes. `thread/start` and then `thread/name/set` store an empty session, without using the model. `codex resume <id>` opens it. Claude takes `--session-id` |
| Does Codex accept trust for one session in the terminal? | Yes, with `-c projects=…`. It did not ask, and `~/.codex/config.toml` did not change |
| Does Claude's trust question reach us? | Yes, as `blocked`, `permission`, "trust this folder" |
| Does Codex's terminal run on its own? | **Not always.** It can use a shared background server. `--no-daemon` prevents that |
| Do our variables reach the programs in the terminal? | herdr-core uses the login shell's variables, not ours. But the `XDG_…` variables that move its files do leak. Its API cannot remove a variable, but `/usr/bin/env -u NAME` can |
| Does Shift+Enter make a new line? | Codex accepts it in the extended form, and also Option+Enter and Ctrl+J. The stable xterm.js sends a plain Enter, so Sente needs a small rule. Only the beta (6.1) knows the extended keyboard mode |
| What survives if herdr-core's server is killed? | Everything. It starts again at the next request, with all terminals |
| What survives if the process that holds the terminals is killed? | Nothing. Every terminal ends with the reason `holder_lost`. Sente has to start them again by their IDs |
| How long can the socket's path be? | 103 bytes on a Mac. Keep it short, such as `~/.sente/hc.sock` |

## Step 1 results

Checked on 2026-12-23 with the same versions and short real turns (`haiku`, `gpt-6-luna`). Nothing contradicts the plan.

| Question | Result |
|---|---|
| Plan mode in Codex's terminal | Works, if it is stored in the session first. There is no option for it: `-c collaboration_mode` is refused, and `/plan` as the first prompt is sent as text |
| Codex's other settings | Model, effort and reviewer carry over from the stored session too. `-a on-request` alone is not enough for "Asks before acting", because the user's own default reviewer still answers |
| Statuses from Codex | `idle`, `working`, `blocked` with `kind` permission, `done`. `idle` after an interrupt. It gives no text for the reason |
| Statuses from Claude | The same, and the reason in words: "trust this folder", "approve Bash: touch …", "answer: Tea or coffee? (Tea · Coffee)" |
| When `done` becomes `idle` | At the next key press in that terminal |
| New-line keys | Both agents accept Shift+Enter in the extended form, Option+Enter and Ctrl+J |
| API keys | With `ANTHROPIC_API_KEY` set, Claude's terminal uses the key. Without it, the subscription |
| Whose variables a terminal gets | Those that herdr-core was started with. Started from inside a Claude Code session, it passed on that session's ID and messaging token. **Sente must start it with a cleaned environment** |
| `hc update` | Restarts only the session it is called in. Another session kept its process and its terminals, and the new program could still talk to it |
| Claude's trust question | Trusting a folder covers plain folders inside it, but not Git repositories inside it |

## Results of steps 2 to 5

Checked on 2026-12-23 with the same versions, and short real turns (`haiku`, `gpt-6-luna`).

| Check | Result |
|---|---|
| Start a real Claude in a terminal | 0.7 s until it is idle. Its own title for the task shows in `sente ls` |
| One terminal in two windows | Both show the same, and both can type. The one used last decides the size |
| Kill the daemon | The program keeps running. The next daemon finds it again in 0.06 s |
| Kill herdr-core's server | The program keeps running. The window is drawn again in 0.15 s |
| Move a chat, Claude and Codex | Refused during a turn. Afterwards both remembered a number from the chat, with the same mode and effort |
| Start an ended terminal again | The conversation continues |
| Stop the agent | Gone after 0.7 s. herdr-core ends with its last terminal |
| `~/.codex/config.toml` | Unchanged |
| `sente probe claude` and `probe codex` after the adapter changes | All nine checks pass for both |
| `sente probe terminals` | All eight checks pass with herdr-core 0.1.23 |
| The probes clean up | They delete their own sessions from Codex's history, also after Ctrl+C. All others stay |
| Can the automated tests fail? | We put 14 mistakes into a copy of the code, one at a time. The tests noticed 13. The last one is now covered: without confirming what it receives, the daemon would get no more status changes after 256 KB |

When the daemon is killed, an open window in the command line ends and says that the agent keeps running. `sente open <id>` shows it again.

`sente ls` says `stopped` for a saved session whose agent does not run, and `idle` only for an agent that waits. The user had taken the first for running agents, so the overview in the app should show the difference too.

What herdr-core does differently from what we expected, and what Sente does about it:

- **Without a viewer that counts, the size becomes 200 by 120.** So the daemon keeps one stream of its own per terminal, and only that one types and sets the size. Every window only watches. While no daemon runs, the size is still lost, so a window sets it again when it opens.
- **`server.stop` answers before the server is gone,** and until then it refuses new terminals. Sente waits until the socket is closed.
- **A daemon that is killed while it starts a terminal** can leave a program that no session knows. The next daemon ends it.

Two limits to know:

- **Codex shows no title for its task.** An empty Codex session is only stored once it has a name, so Sente names it after the folder, and Codex keeps that name.
- **Your own Claude rules still count.** A command that your settings allow is not asked about, also in "Asks before acting".

## Step 6 results

Checked on 2026-12-23 in the built Mac app and in Chrome with a stand-in for the agent, and in WebKit with real agents.

| Check | Result |
|---|---|
| Size | The program gets the window's size. Three quick changes arrive as one |
| Two windows of different sizes | The one used last decides, also after typing only |
| 11 MB of output at once | 0.3 s in the Mac app. In Chrome, no frame took longer than 22 ms |
| Kill the daemon | Typing works again after 0.3 s, without a click |
| Leave and come back | The connection is closed and opened again, with the same screen |
| An agent that has ended | "Start again" continues a real conversation, with the focus in the terminal |
| A program asks the terminal something | It gets one answer, from herdr-core, and none from the window |
| Security policy | Styles are allowed, scripts are as strict as before. Without the change, WebKit blocks the styles of xterm.js |
| Can the automated tests fail? | We made five mistakes, one at a time, and the tests noticed all of them |

- **xterm.js answers questions from programs by itself,** and its public interface does not tell these answers from typing. Sente uses an internal event of xterm.js to pass on only what the user types. A test covers it, so an update that changes this is noticed.
- **Low contrast is corrected,** because programs choose colors that cannot be read on every background. An agent with a dark theme still draws dark areas in a light window. That is a setting of the agent.
- **A bar below the terminal** says that the agent has ended. It must not cover the terminal, because the last lines often say why.

- **A held key repeats, also in the chat.** Holding a letter used to offer its accents and typed it only once. macOS reads this setting once for the whole app, so the chat and the terminal cannot differ. Sente switches the offer off in `mac.rs`. Accents still work with Option, such as Option+E and then `e`. macOS does this only in the active window, so automated checks cannot see it. The user tried both on 2026-12-24.

## Step 7 results

Checked on 2026-12-24 with a stand-in for the agent, in Chrome and in the built Mac app with real key presses. Then with real agents in WebKit (Claude Code 2.1.358, Codex 0.180.0).

| Check | Result |
|---|---|
| Start a session in a terminal, or move a chat to one | The terminal opens with the focus. The agent hears of one size only |
| Move a real chat, Claude and Codex | Takes 1.0 s and 1.7 s. The terminal shows the conversation so far and continues it |
| A turn starts while the question about moving is open | The move is refused, and the turn goes on |
| Move in the middle of a turn | Asks first, and then stops the turn |
| A terminal needs the user | It counts in the overview and has a card with the agent's reason, which opens the terminal |
| ⌘[ in a terminal | Shows all sessions, and the agent gets no key. Does nothing while a dialog is open |
| Quit with only idle terminals | Asks nothing, and they keep running |
| Can the automated tests fail? | We made 15 mistakes, one at a time, and the tests noticed all of them |

- **Moving always asks,** because it cannot be undone. The question names what would stop, and says if a message was typed but not sent.
- **"Read the chat"** shows what was said before the move, without a message box.
- **"Stopped" is a state of its own in the app too,** with a square mark. A chat that was idle for 15 minutes is stopped, and its next message starts the agent again.
- **"Stop agents and quit" also closes idle terminals,** so the question says how many.
- **The size of a terminal is measured before it is shown,** in an invisible one of the same size. An agent that hears of two sizes while it starts would draw its first screen twice.

## Step 8 results

Checked on 2026-12-24 in the built Mac app, with a stand-in for the agent and then with both real agents, without turns (Claude Code 2.1.358, Codex 0.180.0, herdr-core 0.1.23). The tests used a clipboard of their own.

| Check | Result |
|---|---|
| Emoji widths, compared with herdr-core | All 3,951 emoji that Unicode recommends match. Before, 2,156 did not, mostly those with a skin tone. Of 122,716 single characters, 4 that nobody uses differ, and accents without a letter at the start of a line |
| Shift+Enter, Option+Enter, Ctrl+J, and pasting several lines | A new line in both agents. Nothing was sent |
| Pasted escape codes | Stay text. With xterm.js alone, they could end the paste and press Enter |
| Select with the mouse | Claude copies at once. Codex waits for Ctrl+C or ⌘C. With Option, the window selects, and ⌘C copies |
| A program copies (OSC 52) | Works for short and long texts. Programs cannot read the clipboard |
| Links | ⌘ and a click opens each one once, and the agent does not hear of it. The real address shows under the pointer |
| Switch between light and dark | Programs are told, and get the new colors if they ask |
| 50 MB of output at once | 1 s. An approval in another session shows after 12 to 93 ms, and 8 to 15 ms without the output. Ctrl+C stops the output after 18 ms |
| Output at the speed of an agent | 60 frames a second. 5 of 487 frames took longer than 25 ms |
| Memory of the page | Levels off at about 370 MB after 800 MB of output. The daemon stays at 16 MB |
| Can the checks fail? | We made 20 mistakes in the code for the unit tests, and 6 in the app. All were noticed |

- **Both agents now use the whole screen and follow the mouse.** A plain click or drag is theirs. That is why links need ⌘, and why the window selects only with Option.
- **⌘C reaches a program only if it asked for more keys than a plain terminal has.** Others, such as an editor that an agent opens, could take the key for commands.
- **The page cannot copy by itself.** WebKit allows it only right after a click or a key press. Tauri delivers small pieces of output in a way that counts as one, and larger pieces in a way that does not, so it would have failed only sometimes. The Mac side of the app uses `pbcopy` instead.
- **Until an agent has turned on its paste mode, line breaks are pasted as spaces.** It would take each one as Enter.
- **Links whose address is not in the text** work until the terminal is left. herdr-core does not repeat them to a window that connects again. Addresses in the text always work.
- **Some Indian scripts** can still be off by a cell where letters merge.

## Step 9 results

The final checks ran on 2026-12-24 on an Apple M4 Pro with both real agents and short turns (`haiku`, `gpt-6-luna`, Claude Code 2.1.358, Codex 0.180.0, herdr-core 0.1.23). All 14 [checks](#checks) pass. No code had to change.

| # | Check | Result |
|---|---|---|
| 1 | Start with the chosen settings | Folder, model, effort, ID and all three modes are right in both agents |
| 2 | Move a chat | Takes 0.7 s for Claude and 1.3 s for Codex. Both add 1 to a number from the chat. In 57 and 133 looks at the running processes during the move, the two never overlapped |
| 3 | Move during a turn, or with a command left running | Refused with the reason, and with the name of the command. The turn goes on |
| 4 | States in the overview | Working shows 0.01 s after Enter. Idle and needs you show at most 0.13 s after the agent's screen does |
| 5 | Quit the app during a turn and open it again | Every cell, the cursor and the modes are the same as in a window that stayed, for both agents |
| 6 | Kill the daemon, then herdr-core's server, then the process that holds the terminals | The agent survives the first two, and typing works again. After the third, the session shows as interrupted, and the agent remembers the conversation when it is started again |
| 7 | 50 MB of output | Done in [step 8](#step-8-results), with a stand-in for the agent |
| 8 | Keys, copying and pasting | New-line keys, copying and pasting in step 8. Esc stops a turn within 0.1 s. Ctrl+C, the arrows and accents work in both |
| 9 | Emoji, colors, frames and resizing | Emoji, colors and 60 frames a second in step 8. Both agents draw themselves again at 64, 110 and 150 columns, and fit |
| 10 | Codex's settings, Claude's trust question | `~/.codex/config.toml` is unchanged. The overview says "trust this folder" |
| 11 | The user's own Herdr | Same processes, terminals and settings as before |
| 12 | Variables and login | Neither the agents nor their commands get anything from Sente or from another Claude Code session. Both agents use the subscription |
| 13 | Sessions from Phase 1 | Made with the last Phase 1 version and opened with this one: both keep their history, go on in the chat, and move to a terminal |
| 14 | "Stop agents" | Nothing is left after 0.7 s |

We made the checks fail on purpose: with a second process that names the session, another letter on the screen, a lost mouse mode, and planted variables in the daemon and in Codex itself. All were noticed.

- **Commands that Codex runs can still see an API key,** if the user's shell sets one, because Codex loads the shell's own settings for them. Codex itself does not get the key.
- **Claude stops using its question tool after it was refused twice,** and asks in plain text. The session then shows as idle, not as needing you.
- **Not tested:** pasting a picture into an agent, restarting the Mac with terminals open, and any other Mac.

## What to build

```mermaid
flowchart TB
    X["xterm.js in the page"]
    A["app window"]
    CLI["sente command line"]
    D["daemon"]
    H["herdr-core, in a session of its own"]
    T1["claude"]
    T2["codex"]
    X <-->|"raw bytes, one channel per terminal"| A
    A <-->|"one connection per open terminal"| D
    CLI <-->|"one connection per open terminal"| D
    D <-->|"start, status, end, and bytes"| H
    H --> T1
    H --> T2

    classDef ui fill:#dbeafe,stroke:#1e3a8a,color:#000
    classDef core fill:#dcfce7,stroke:#14532d,color:#000
    classDef agent fill:#fef3c7,stroke:#78350f,color:#000
    class X,A,CLI ui
    class D,H core
    class T1,T2 agent
```

### Daemon protocol

This becomes version 4, because an older client could not show a terminal session.

- **A terminal gets its own connection.** After `hello`, `attach_terminal` turns that connection into a stream of frames: output, input, size, and how much the client has processed. A busy terminal can then never delay an approval, and a client that is too slow gets a fresh picture instead of a backlog.
- **Everything else stays as it is.** Starting, moving, stopping and watching a terminal session are normal requests. Its state arrives in the same overview.
- **New requests:** `move_to_terminal`, and `start_terminal` to start an ended one again. `start_session` gets a choice between chat and terminal.
- **`shutdown` says what happens to terminals.** "Stop agents" ends them. A new version of the daemon, or logging out, leaves them running (`keep_terminals`).
- **Nothing is stored in Sente's database** of what a terminal shows. herdr-core keeps the screen and its history in its own folder, which only the user can open.

### Adapters

Each adapter also returns the command for a terminal, from the same start options as the chat: folder, mode, model, effort, ID and trust. All three modes work in both terminals, so the UI needs no new capability for them.

- **Claude** takes everything as options: `--session-id` or `--resume`, `--permission-mode`, `--model` and `--effort`.
- **Codex** gets its settings through the stored session, not through options. Sente creates or opens the session with `codex app-server`, stores model, effort, mode and reviewer with `thread/settings/update`, and ends that process. Then it runs `codex resume <id> --no-daemon -c projects=…`. Do not add `-m`: it resets the effort to the user's default. Do not add `-c` for the effort or the reviewer: Codex shows a warning that it is deprecated.

### Session states

| The agent reports | Sente shows |
|---|---|
| Nothing yet | Starting |
| `working` | Working |
| `blocked` | Needs you, with the agent's reason if it gives one |
| `idle`, `done` | Idle |
| `error` | Failed, with the message |
| The program ended by itself | Idle, with "Ended", and a button to start it again |
| The terminal was lost, for example after a restart of the Mac | Interrupted, with the same button |

A terminal session that needs you opens its terminal. Its card has no answer buttons, because Sente never types an answer for the user. That includes Claude's trust question.

### Moving a chat

1. If a turn is running or a command was left behind, say which one, and ask. Both end with the chat's process.
2. Interrupt the turn, stop the agent, and wait until its processes are gone. Only one process may write to a session.
3. Start the terminal with the same ID, folder, mode, model and effort. In Phase 0, Codex fell back to the user's default effort.
4. Only once the terminal runs, make the chat read-only. If the program could not be started at all, the chat stays a chat.

A chat without any message has no conversation to resume, so the terminal starts a new one with a known ID.

### herdr-core

- **Its own session,** named `sente`, with its own socket in `~/.sente/terminals`. Sente never talks to the user's running Herdr. With `SENTE_DATA_DIR`, the `XDG_…` variables move all of herdr-core's files to that folder too. The programs in a terminal get none of these variables.
- **Started with the user's login environment,** because programs in it get what herdr-core was started with.
- **No messages of its own.** Herdr can type notes into an agent's terminal. Sente turns that off for each terminal it starts.
- **Recognizing terminals:** each one carries the ID of its Sente session as a label. A new daemon finds them again that way.
- **Ending:** Sente stops its herdr-core once no terminal is left. "Stop agents" ends the terminals too. A running terminal keeps the daemon alive, like any agent.

### In the app

- One terminal is shown at a time. Leaving a session detaches it, and coming back repaints it.
- Everything typed goes to the terminal, except ⌘ shortcuts. ⌘C copies the selection, and ⌘V pastes. If nothing is selected in the window, ⌘C goes to the agent, which may have a selection of its own.
- Option types special characters, as in the Mac's own Terminal.
- Links open in the browser with ⌘ and a click, and only `http` and `https`. A plain click goes to the agent.
- A program may put text on the clipboard, but never read it.
- Colors follow the light or dark appearance of the app.
- xterm.js adds style elements, so the page's security policy allows inline styles. Scripts stay as strict as they were.

## Steps

Run `cargo test`, `cargo clippy`, the Windows check (without `app`) and the UI tests after each step.

**Part A: the daemon, without a UI**

1. **Open questions, with real agents. Done,** see [Step 1 results](#step-1-results). Plan mode in Codex's terminal, whether Claude accepts the same new-line keys, which statuses both agents send during a real turn, whether removing `ANTHROPIC_API_KEY` works as in the chat, and whether `hc update` leaves Sente's session alone. **Stop if an answer contradicts this plan.**
2. **herdr-core module. Done.** Connect, start, list, end, follow events, and pass bytes in both directions. Record real frames, and replay them in the tests.
3. **Terminal sessions. Done.** The commands from the adapters, the states, protocol version 4, and finding terminals again after a crash. The automated tests use a stand-in for herdr-core, so that they can never reach the user's own.
4. **Moving a chat. Done.**
5. **Command line. Done.** `sente chat --terminal`, `sente move <id>`, and `sente open <id>`, which shows a terminal session in your own terminal. Add `sente probe terminals`.

**Stop and show the user:** one Claude terminal open in two windows, and still there after the daemon was killed.

**Part B: the app**

6. **The terminal view. Done,** see [Step 6 results](#step-6-results). Show, type, resize, leave and come back. **Stop and show the user,** because this is the part that has to feel right.
7. **Everything around it. Done,** see [Step 7 results](#step-7-results). The choice in "New session", "Open in terminal" in the chat, the states in the overview, quitting, and a way to leave the terminal with the keyboard, because Tab goes to the agent.
8. **Details. Done,** see [Step 8 results](#step-8-results). Copy and paste, links, new-line keys, emoji widths, light and dark, and very fast output.
9. **Final checks and write-up. Done,** see [Step 9 results](#step-9-results). Run the checks below with real agents and record the results in the design doc.

## Checks

For each one, first show that the check can fail.

1. Both agents start in a terminal with the chosen folder, mode, model and effort, and with the ID that Sente stored.
2. Both agents remember the conversation after moving from a chat. At no moment do two processes have the same session open.
3. Moving during a turn, or with a command left running, asks first and names it.
4. Working, needs you and idle show in the overview within a second, for both agents.
5. Quit the app during a turn and open it again. The screen matches one that was never closed, compared by a program.
6. Kill the daemon, and then herdr-core's server. The terminals keep running and are found again. Kill the process that holds them: the sessions show as interrupted, and remember the conversation after starting again.
7. While one terminal prints 50 MB, an approval in another session arrives as fast as before, and the memory of the app and the daemon stays limited.
8. New-line keys, Esc, Ctrl+C, arrows, accents, copying, and pasting several lines work in both agents. Pasting never sends a message by itself.
9. Emoji, wide characters, colors and resizing look right in the Mac app, at 60 frames a second while an agent writes.
10. `~/.codex/config.toml` stays unchanged. Claude's trust question shows in the overview.
11. The user's own Herdr has the same terminals and settings as before.
12. The programs in a terminal get no variables from Sente or from a Claude Code session, and use the subscription.
13. Sessions from Phase 1 still open after the upgrade, and its automated tests still pass.
14. Nothing is left running after "Stop agents".

## Not in Phase 2

- Plain shell terminals, unless decision 5 changes.
- Several terminals side by side.
- Moving from a terminal back to a chat.
- Search in a terminal, and dropping files into it.
- Reading a terminal aloud with VoiceOver. xterm.js has a mode for it, which costs speed.
- Windows and remote machines. Keep the paths and the socket behind the existing `location.rs`.

## Risks

| Risk | What we do |
|---|---|
| herdr-core changes or is abandoned | One module knows it, `sente probe terminals` checks each version, and `portable-pty` stays the fallback |
| Its holder process crashes and ends every terminal | The conversations are safe, because the agents store them. Sente starts them again by ID. What was typed but not sent is lost |
| Resizing makes an agent print its screen again, so the history shows lines twice | Tell herdr-core the size before the agent starts, and resize only when the window has stopped changing |
| The size falls back to 200 by 120 when nobody watches | The daemon always watches, see [the results](#results-of-steps-2-to-5) |
| A terminal session tells us less than a chat | The overview shows state and reason only. For approvals in the overview, use a chat |
| WebKit draws text differently from Chrome | Look at every step in the Mac app itself |

## Done when

Every check passes on Mac, the user has used terminals for real work, and the design doc records the results. Then stop. Phase 3 needs its own plan and the user's go-ahead.
