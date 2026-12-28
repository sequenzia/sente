# Sente: Agent Control Plane

## Start here

**The design is agreed, and Phases 0, 1 and 2 are done.** This file is the design reference. See the results of [Phase 0](#phase-0-results), [Phase 1](#phase-1-results) and [Phase 2](#phase-2-results). The details of Phase 1 are in [phase-1-daemon-chat-overview.md](phase-1-daemon-chat-overview.md). Those of Phase 2 are in [phase-2-terminals.md](phase-2-terminals.md). Phase 3 is built and checked except for two points, see its [results](#phase-3-results) and [phase-3-daily-use.md](phase-3-daily-use.md).

Versions and behavior below were checked on 2026-12-19, and some again on 2026-12-22 where noted. Where they differ from the Phase 0 results, the results are newer. These tools change weekly, so recheck anything version-specific before relying on it.

## Goal

Sente is a custom control plane for managing and orchestrating several coding agents efficiently, across several repositories at once. It starts as a simple version of something like [Orca](https://github.com/stablyai/orca), limited to the fundamentals, and should be able to grow into more.

**Must have**
- Run Claude Code and Codex.
- Several agents at once, across repositories and within the same repository.
- A structured **chat mode**: the app draws its own UI from typed events.
- A **terminal mode**: the agent's real terminal UI.
- Mac desktop support first, then Windows to the same standard.

**Later**
- Orchestration: a lead agent coordinating several others. The first workflow is "take an issue and produce a reviewed PR". This could grow into a software factory, an auto-research platform, or both.
- Remote sessions: agents on another machine, controlled from the Mac. Controlling the Mac from other devices comes after that, if at all.
- Antigravity.
- Sharing: first a small group of trusted users, then possibly a wider audience.

**Out of scope for now:** account switching, mobile apps, a built-in browser, Linux desktop builds.

## Status of decisions

| Topic | Status |
|---|---|
| Agents: Claude Code and Codex first | Decided |
| Both chat and terminal modes | Decided |
| Mac first, then Windows, remote later | Decided 2026-12-22 |
| Moving a chat to the terminal is one-way | Decided 2026-12-22 |
| Personal use first, trusted users later | Decided 2026-12-22 |
| Close keeps agents running, quit asks, reboot offers resume | Decided 2026-12-22; built. Quitting from the Dock does not ask |
| Remote means agents on another machine, controlled from the Mac | Decided 2026-12-22 |
| First workflow: issue to reviewed PR, run by a lead agent | Decided 2026-12-22 |
| Agents work autonomously within limits and ask only when necessary | Decided 2026-12-22 |
| React with TypeScript for the UI | Decided 2026-12-22 |
| Rust for the backend | Strong preference |
| Tauri for the desktop shell | Leaning; used in Phases 1 and 2, and passed the checks of every phase on Mac. Electron is the fallback |
| Separate daemon that owns the agents | Suggested; built in Phase 1 |
| `claude-codes` behind our own adapter | Suggested; worked in Phases 0 and 1 |
| herdr-core for terminals | Decided 2026-12-23, as the copy that the user has installed; built in Phase 2, and passed its checks on Mac |
| Overview of all sessions as the home screen | Decided 2026-12-22 |
| Worktrees in Phase 1 | Decided 2026-12-22 |
| Orchestration as a client of the daemon, not part of it | Decided 2026-12-22 |
| Lead agent controls workers through a Sente MCP server | Decided 2026-12-22 |
| Sente does commits, pushes and PRs for workers | Decided 2026-12-22 |
| Only the user merges | Decided 2026-12-22 |
| The other provider reviews by default | Decided 2026-12-22 |
| First run shape: a lead, one implementer, one reviewer, one branch | Decided 2026-12-22 |
| Phase order below | Decided 2026-12-22 |

## Architecture (suggested)

```
UI (web app in Tauri)
      |  one protocol, same for local and remote
Daemon (Rust)  <- owns processes, sessions, event log, files, Git
      |-- Claude chat adapter  -> claude (JSON lines over stdin/stdout)
      |-- Codex chat adapter   -> codex app-server (JSON-RPC over stdin/stdout)
      |-- Terminal backend     -> herdr-core, or portable-pty
      '-- ACP adapter (later)  -> Antigravity
```

Suggested workspace:
- `core`: session model, event types, agent adapters. No UI code.
- `daemon`: owns agent processes, so closing the window does not kill them.
- `cli`: the Phase 0 test program, later a full client for scripts and automation.
- `app`: a thin Tauri client. The UI is React with TypeScript, with xterm.js for terminals.

Keep the UI a plain web app that only talks to the daemon. Tauri-specific code should cover only windows, menus and notifications, so switching to Electron stays cheap.

### Adapter sketch

```rust
// Illustrative, not compiled.
trait ChatAdapter {
    async fn start(&mut self, opts: StartOptions) -> Result<NativeSessionId>;
    async fn send(&mut self, text: String) -> Result<()>;
    async fn interrupt(&mut self) -> Result<()>;
    async fn answer(&mut self, request_id: RequestId, decision: Decision) -> Result<()>;
    fn events(&mut self) -> impl Stream<Item = AgentEvent>;
    // AgentEvent: text, tool call, approval request, question, turn end, usage, error
}
```

The two agents do not offer the same choices, so the shared types need room for the differences:
- **Decisions:** Codex command approvals accept allow once, allow for the session, allow with a rule, decline, and decline and stop. Claude takes allow or deny, and can suggest permission rules. Pass each agent's own options through unchanged.
- **Questions:** both agents can ask the user a question, which is not an approval.
- **Capabilities:** each adapter declares what it supports, such as steering a running turn. The UI reads those flags, never the agent's name.
- **Raw payload:** keep the original message with each event, so nothing is lost when the shared types fall behind.

Terminals need a separate interface because they produce bytes, not events.

### Session record

Store at least: our session ID, host ID, provider, mode, repository, working folder, worktree and branch (if any), native session ID, agent version, state, login type (subscription or API key).

States: starting, working, needs you (approval or question), idle, usage limit reached, interrupted, failed. Whether a session is a chat or a terminal is stored next to its state.

### Overview screen

The home screen lists every session across all repositories, with the ones waiting on the user first. This is the main thing that makes many agents manageable.

### Worktrees

- Sente creates worktrees itself with Git, so Claude and Codex behave the same.
- When starting a session, offer the current folder or a new worktree. Default to a new worktree if another session is already active in that folder.
- Never delete a worktree with uncommitted changes without asking.

### Permissions and autonomy

Agents work without asking inside their limits. Sente uses each agent's own controls and never auto-answers an approval to imitate a mode the agent lacks.

| | Claude Code | Codex |
|---|---|---|
| Default | `--permission-mode auto` | `workspace-write`, `on-request`, `auto_review` |
| Who reviews risky actions | A background classifier | A reviewer agent |
| After 3 blocks in a row | Asks us to approve each further action | Ends the turn |
| Network | Allowed, subject to the classifier | Off by default |
| Committing in a worktree | Works | Blocked by the sandbox, so it needs an approval |

- The default can be changed per repository and per session. Never default to full access.
- Set Claude's mode explicitly. `claude -p` starts in Manual mode otherwise.
- These are not hard guarantees. [Anthropic's docs](https://code.claude.com/docs/en/permission-modes) say auto mode "reduces permission prompts but does not guarantee safety."
- Claude's auto mode lets it push to any branch of the current repository, including the default one. Turn on branch protection in GitHub, because a local rule can be missed.
- **Tested 2026-12-22 with Codex 0.179.0 on Mac:** in `workspace-write`, editing a file in a linked worktree worked, `git commit` failed because the main checkout's `.git` is write-protected, and there was no network.

### Lead agent and workers (Phase 4)

The first workflow is "take an issue and produce a reviewed PR":
1. The user picks an issue. Sente starts a lead agent.
2. The lead splits the work and starts workers, each in its own worktree.
3. Workers implement and run the tests.
4. A separate agent reviews the result, by default from the other provider: Codex reviews Claude's work, and the reverse.
5. Sente opens the PR. The user reads and merges it.

How it works:
- **Sente gives the lead an MCP server** with a few tools: start a worker, send a message, wait, read the result, commit, open a PR. Both agents support MCP. A command-line tool would run inside the agent's sandbox, which may block it.
- **There is no workflow engine.** The steps live in the lead's instructions.
- **Sente does the Git writes,** because a Codex worker needs an approval to commit. It only touches the session's own branch. It never pushes to the default branch, force-pushes or merges.

Limits:
- A worker never gets more permission than its lead.
- Worker approvals go to the user. A lead cannot answer them.
- Workers cannot start workers.
- Each run has a maximum number of workers, because parallel agents use up plan limits quickly.

### Close, quit and reboot

- **Close the window:** the daemon and agents keep running.
- **Quit:** if agents are running, ask whether to keep them running or stop them.
- **Reboot or daemon crash:** when the daemon next starts, it marks sessions whose process is gone as interrupted and offers to resume them. It does not need to launch at login.
- Claude chat runs over pipes, so a daemon crash or update ends its running turn. Do not update the daemon while turns are running.
- If this proves too complex, ship close and a simple quit warning first.

### Keeping the later goals possible

Do these from the start, because they are expensive to add afterwards:
1. The UI, the CLI and any future orchestrator use the same daemon protocol. Nothing is possible only from the UI.
2. Several clients can be connected at once. The first valid answer to an approval wins, and the others are told it is resolved.
3. Events record who sent a prompt or answered an approval: which client, and whether it was a person or automation.
4. One person per daemon. Other users run their own daemon with their own logins.
5. Sente starts the user's own installed, unmodified `claude` and `codex`. It never reads or stores their credentials.
6. The daemon can run commands, so it listens on a socket or named pipe that only its user can open, not an open localhost port.

Do not build orchestration, schedules or budgets until Phase 4. They can be added on top of this protocol.

### Choices that keep remote Linux easy

1. The UI talks to local and remote daemons with the same protocol. Carry remote connections over SSH.
2. Every session belongs to a host, and so do its file paths.
3. File access, Git and agent logins stay on the daemon's machine. The UI never reads the disk.
4. Number the events and store them in the daemon, so a UI can reconnect and catch up.

Only the daemon runs on the Linux machine, so Tauri's Linux rendering problems do not apply.

## Claude Code

### How it works

The official [Agent SDK](https://code.claude.com/docs/en/agent-sdk/overview) (Python and TypeScript only) is a wrapper. It starts the `claude` program and exchanges JSON lines with it. Tools, skills, MCP, hooks, subagents and permissions live in `claude` itself.

Recorded from SDK 0.3.353 talking to a stand-in for Claude Code. Launch flags:

```
--output-format stream-json --verbose --input-format stream-json
--permission-prompt-tool=stdio --setting-sources=user,project,local
--include-partial-messages
```

Messages (one JSON object per line):

```jsonc
// app -> claude: first message
{"type":"control_request","request_id":"1","request":{"subtype":"initialize"}}

// app -> claude: a prompt
{"type":"user","message":{"role":"user","content":"hi"},"parent_tool_use_id":null,"session_id":""}

// claude -> app: approval request (this one was hand-written for the test)
{"type":"control_request","request_id":"cli-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"t1","permission_suggestions":[]}}

// app -> claude: approval reply
{"type":"control_response","response":{"subtype":"success","request_id":"cli-1","response":{"behavior":"allow","updatedInput":{"command":"ls"},"toolUseID":"t1"}}}
```

### What was and was not tested

**Worked** against the real Claude Code 2.1.353, sent from a plain Python script with no SDK: `initialize`, `set_permission_mode`, `set_model`, `mcp_status`, `get_context_usage`, `get_settings`, `list_models`, `interrupt`, `reload_skills`, `get_binary_version`. An unknown request returned a clean error.

**Tested later, in Phase 0:** real conversations, approvals, interrupts and resuming, all from Rust. See [Phase 0 results](#phase-0-results).

### The `claude-codes` crate

- [Community Rust crate](https://github.com/meawoppl/rust-code-agent-sdks), Apache-2.0, not from Anthropic. Version checked: 2.1.353.
- Nearly all of it is written by one person. It was active on 2026-12-18.
- Covers streaming, approvals, interrupt, resume, fork, images and choosing a session ID.
- Has typed versions of 6 control requests, out of roughly 40 in the SDK. The rest can be sent and read as raw JSON (`ClaudeInput::Raw`, `receive_raw`).
- Its README says the protocol is unstable.

**Suggested approach:** write a thin adapter of our own, using the crate for message types and raw JSON for gaps. Pin the Claude Code version and run a small test suite before moving to a new one.

**Fallback:** run the official SDK in a small Node process behind the same adapter. The cost is shipping Node.

**What we give up without the SDK:** versions that are guaranteed to match, custom tools inside our process (use a Rust MCP server instead), session list and rename helpers, and official support.

### Things to watch

- **Do not use `--bare`.** It ignores the subscription login. [Anthropic's docs](https://code.claude.com/docs/en/headless) say it will become the default for `-p` in a future release, so recheck this when updating.
- **Folder trust:** `claude -p` runs a project's hooks and MCP servers with no trust prompt, even in a new folder. Assume chat mode does the same, and have the app ask before opening a new folder.
- **Stray variables:** `ANTHROPIC_API_KEY` or `ANTHROPIC_AUTH_TOKEN` in the environment takes priority over the subscription. Show which login is in use.
- **Feature detection:** the `system/init` event has an optional `capabilities` list. Prefer it to comparing version numbers.
- **Stopping:** interrupt the turn before ending the process. SIGTERM leaves the turn unfinished.

### Login and terms

- Using your own Claude subscription works. Agent SDK and third-party app usage [currently counts against normal plan limits](https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan). Anthropic paused a plan to change that, so it could return.
- If the app is ever given to others, [Anthropic's rules](https://code.claude.com/docs/en/legal-and-compliance) say developers should use API keys. They cannot offer Claude.ai login or route requests through users' plans. The same page says this does not stop an end user signing in to the unmodified Claude Code program with their own subscription. A shared launcher like Sente is not addressed (checked 2026-12-22). Settle this before sharing.
- The same page says plan limits "assume ordinary, individual usage of Claude Code and the Agent SDK." Unattended factory or research runs may need an API key.

## Codex

- Chat mode uses `codex app-server`: JSON-RPC, one message per line over stdin/stdout. [Docs](https://developers.openai.com/codex/app-server).
- Main calls: `initialize`, `thread/start`, `thread/resume`, `thread/fork`, `turn/start`, `turn/steer`, `turn/interrupt`.
- Main events: `item/started`, `item/agentMessage/delta`, `item/completed`, `turn/completed`.
- Approvals arrive as requests: `item/commandExecution/requestApproval`, `item/fileChange/requestApproval`, `item/permissions/requestApproval`.
- Generate types that match the installed version: `codex app-server generate-json-schema --out ./schemas` (or `generate-ts`).
- `codex-codes` (same author and license as `claude-codes`) wraps this in Rust.
- One app-server can serve many threads. T3 Code and Orca both share servers between chats.
- It can also listen on a Unix socket, and its docs describe rejoining a running thread. That could let Codex turns survive a daemon restart. Not tested.
- **Sharing:** the docs say app-server authentication "has never been permitted for commercial or hosted services" (checked 2026-12-22). Settle this before sharing.

## Terminal mode

**Built with [herdr-core](https://github.com/herdrdev/herdr-core) (`hc`)**, see the [Phase 2 results](#phase-2-results).
- Apache-2.0, written in Rust, v0.1.23, API marked as preview. Sente uses the installed copy and checks its version and features. Include a fixed copy before anyone else uses Sente.
- Keeps terminals alive after the app closes, and has a JSON-RPC API over a Unix socket or Windows named pipe.
- Supports remote machines over SSH.
- Prebuilt for Mac and Linux (x86_64 and ARM) and Windows (x86_64 only).

**Fallback:** `portable-pty`. Terminals then live only as long as our daemon.

**Agent status:** Claude Code and Codex both report status through OSC 7501, a terminal status protocol. herdr-core reads it for Sente. Claude Code gives its reason in words, and Codex only the kind, such as permission. Hooks are the richer option, for later.

## Opening a chat in the terminal

This is one-way: a chat can move to the terminal, but not back.

1. If a turn or a command is still running, name it and ask first. Then stop the chat process, because only one process may write to a session at a time.
2. Run `claude --resume <id>` or `codex resume <id>` in a terminal, in the same folder.
3. Make the chat read-only and show that it continued in the terminal.

Because nothing returns to chat, Sente does not need to import terminal history. Its own event log is enough to show past chats.

Background work, such as a dev server, ends with the chat process. That is why Sente asks.

Sessions started in terminal mode still need their ID, so they can be resumed after a reboot:
- Claude: choose it at launch with `--session-id <uuid>`.
- Codex: there is no such option. Sente first stores an empty session through `codex app-server`, with its mode, model and effort, and opens that one with `codex resume <id>`.

## Antigravity (later)

T3 Code and Orca both run it through ACP (Agent Client Protocol), using Google's `agy` CLI. Keep the adapter interface general enough for ACP. Claude and Codex stay on their native protocols.

## Tauri or Electron

Start with Tauri. Rust works with either, because the daemon is a separate process.

- **Tauri:** small app and Rust shell code. It uses WebView2 on Windows and WebKit on Mac, so rendering differs.
- **Electron:** the same Chromium everywhere, but a much larger app.

Evidence against Tauri: [Paseo](https://paseo.sh/blog/i-was-wrong-about-electron) left over Linux rendering, desktop notifications and bundling Node. [OpenCode Desktop](https://typescript.news/articles/2026-04-19-opencode-desktop-electron-tauri-typescript) left over slower WebKit rendering and bundling Bun. A Rust daemon avoids the bundling problems. Rendering on Mac and notifications still need testing.

## Plan

### Phase 0: prove the connections (no real UI)

Build one Rust CLI program, on Mac. Also check that it compiles for Windows, so portability problems show up early. Do this locally until the repository has a Git remote and CI.

**0a. Claude Code**
1. Start `claude`, send `initialize`, and print the models and account.
2. Send a prompt and stream the reply.
3. Trigger an approval. Allow one and deny one. Trigger a question and answer it.
4. Interrupt a running turn, then send another prompt in the same session.
5. Exit, restart, resume by ID, and confirm it remembers the conversation.
6. Confirm it uses the subscription login, not an API key.
7. Stop the agent while it is running a command, and confirm no child processes remain.
8. Run with the autonomous default. Record what reaches our program when an action is blocked once, and when it is blocked repeatedly.
9. Edit and commit in a linked worktree.

**0b. Codex:** repeat the same steps through `codex app-server`.

**0c. Terminals and rendering**
1. Start both agents in herdr-core, detach, reattach, and check the display.
2. Check that status arrives for both agents.
3. Open a chat session in a terminal and confirm it continues.
4. **Tauri check:** in a throwaway page, replay a long streaming chat next to several busy xterm.js terminals on a Mac. If it stutters, use Electron.

**Pass:** every step works on Mac, and one shared event model covers both agents, using capability flags and raw payloads for the differences.
**Reconsider:** if Claude approvals or interrupts are unreliable from Rust, use the Node fallback. If herdr-core falls short, use `portable-pty`.

### Phase 1: daemon, chat and overview
- Move the Phase 0 code into `core` and `daemon`. Store sessions and numbered events, for example in SQLite.
- Build a basic chat UI: streaming text, tool calls, approvals, questions, stop and resume.
- Build the overview screen across repositories.
- Create sessions in a worktree or the current folder.
- Keep pending approvals in the daemon, so a UI restart does not lose them.
- Add the close, quit and resume behavior.
- Support Claude and Codex together before polishing.

### Phase 2: terminal mode
- Show terminals with xterm.js.
- Add the one-way "open in terminal".

### Phase 3: make it useful every day
- A diff view per session, with commit, push and open PR actions done by the daemon.
- Notifications when an agent needs the user.
- Make the CLI a full client: start a session, send a prompt, wait, and read the result as JSON.
- Worktrees prevent file conflicts but are not a sandbox.

### Phase 4: issue to reviewed PR
- Add the Sente MCP server and the lead agent's instructions.
- Show a run as a group in the overview: the lead, its workers and the PR.
- Prove it on one repository before making it general.
- Start with a lead, one implementer and one reviewer on a single branch. Splitting an issue across several implementers also needs a way to combine their branches and resolve conflicts, so add that second.

### Phase 5: Windows
- Run every Phase 0 step on Windows, then bring the app to the same standard as Mac.
- Use a Job Object to stop child processes.
- Claude's Bash sandbox does not support native Windows, so check what limits apply there.

### Phase 6: remote sessions
- Remote Linux daemon over SSH, controlled from the Mac.

### Later
- More workflows, such as auto-research.
- Antigravity.
- Control from other devices.
- Sharing, once the login questions are settled.

## Phase 0 results

Checked on 2026-12-22 on an Apple M4 Pro, with Claude Code 2.1.357, Codex 0.180.0, herdr-core 0.1.23, Tauri 2.13.1 and xterm.js 6.0.0. The models were `haiku` and `gpt-6-luna`.

| Check | Claude Code | Codex |
|---|---|---|
| 0a and 0b, checks 1 to 9 | Pass, three full runs in a row | Pass, three full runs in a row |
| 0c.1 Reattached display, compared by program | Pass | Pass |
| 0c.1 Reattached display, by eye | Pass, confirmed by the user | Pass, confirmed by the user |
| 0c.2 Status arrives | Pass, with the reason it is blocked | Pass, with only the kind of block |
| 0c.3 A chat continues in a terminal | Pass | Pass |
| 0c.4 Tauri rendering | Pass with WebGL, fail without | Same page |

One shared event model covers both agents. The automated tests replay recorded sessions through both adapters, and also check that we send exactly what the real agents accepted.

### Needs a decision in Phase 1

- **Codex saves trust for every folder we open.** `thread/start` with write access adds the folder to `~/.codex/config.toml` as trusted, permanently and without asking. Passing a trust level at launch (`-c 'projects={"<repo>"={trust_level="trusted"}}'`) prevents that, but would also override a folder the user marked as untrusted. The probe does this for its own folders. `sente chat` does not yet.
- **Claude's "allow and remember" can be permanent.** Its suggestions can include a rule saved to the project's local settings. Show this in the label.
- **The user's own Claude rules still apply.** A broad rule such as allowing all of `Bash` means Manual mode never asks. It also seems to let commands skip the auto mode reviewer. The probe turns these rules off for its approval checks.

### Claude Code

- Each Bash command runs in its own process group, so stopping the agent's group is not enough. We follow the process tree instead.
- It does not exit when its input closes during a turn. It needed SIGTERM.
- The auto mode reviewer allows an action the user named in the prompt, and can block the same action when it comes from a file.
- In the terminal it asks to trust the folder, even if a chat already ran there. "Open in terminal" can land on that question.
- Command output arrives only when the command ends. Codex streams it.

### Codex

- **An interrupt can leave a command running.** We measured one for 15 seconds after the turn ended. The adapter now lists what is left with `thread/backgroundTerminals/list` and stops it with `terminate`.
- **Questions arrive in two ways, and the model chooses.** `item/tool/requestUserInput` waits for an answer. More often the questions come inside a normal message, and the turn may continue or end. The adapter answers a running turn with `turn/steer`, and otherwise starts a new turn.
- After 3 denials in a row it ends the turn as `interrupted`, with no error. The reason is only in `guardianWarning`. We report this as stopped by the agent, not by the user.
- Its reviewer allows what the user seems to want, including steps in a file the user pointed to. `auto_review.policy` can make it stricter.
- **Committing in a worktree depends on the model.** The sandbox blocks the commit. The model usually asks for permission and the reviewer allows it, but once it gave up instead. This supports having Sente do the Git writes.
- `account/read` reports the ChatGPT login even when `OPENAI_API_KEY` is set. We did not test which one a turn would use. We remove the variable and force the ChatGPT login.
- The first line of a command's output can be missing from the stream. The full output comes at the end.
- A chat opened in the terminal uses the user's default reasoning effort, not the one set for the chat.

### Terminals

- We compared a viewer that never left with one that reattached, for both agents and for a program that prints colors, emoji and wrapped lines without ever redrawing. No characters differed.
- **xterm.js needs matching emoji widths.** By default it counts emoji such as 🌊 as one cell, and herdr-core counts two, which breaks line wrapping. The Unicode 11 add-on fixes most of them. Joined emoji such as 👩‍💻 needed a small width rule of our own. The grapheme add-on (0.4.0) did not help.
- Terminals keep running when the herdr-core server restarts.
- When the last viewer detaches, the terminal goes back to 200 by 120, although herdr-core's docs say the size is kept.
- Not tested: remote machines, Windows, and a crash of the process that holds the terminals.

### Tauri rendering

The page had a chat with 300 messages and one streaming in Markdown, next to terminals replaying recorded output. Each figure is from about 6 seconds.

| Scene | WebGL, two runs | DOM, one run |
|---|---|---|
| Chat only | 60 fps, 0% dropped | 60 fps, 0% dropped |
| Chat and 4 busy terminals | 60 fps, 2% to 3% dropped, less once warmed up | 40 fps, 29% dropped |
| The same, while scrolling the chat | 60 fps, 0% dropped | 39 fps, 36% dropped |
| Chat and 8 busy terminals | 60 fps, under 1% dropped | 23 fps, 64% dropped |

- Use the WebGL add-on for every visible terminal. Browsers limit how many WebGL views a page can have, so release the hidden ones. We tested 8.
- This measures the page's own frames, up to 60 a second. It was run on one fast Mac.

## Phase 1 results

Checked on 2026-12-23 with Claude Code 2.1.357 and Codex 0.180.0. The daemon, the command line and the app work with both agents. The [twelve final checks](phase-1-daemon-chat-overview.md#final-checks) list what was tested and how.

What matters for later phases:

- **A killed daemon does not stop a busy Claude.** It finishes its turn, and nobody records the rest. The next daemon stops it. Decide before unattended runs (Phase 4) whether a second program should watch the daemon.
- **WebKit is not Chrome.** Two layout faults only showed in the app's own engine: an empty strip in question cards, and a quit question that was 2 pixels high. Check terminals there too.
- **A window that nobody can see is not drawn.** WebKit stops frames for hidden and covered windows, so nothing may depend on them.
- **macOS gives no chance to ask when the user quits from the Dock** without another dependency. The agents keep running then.
- **Sente knows an agent's models only once that agent has run,** because neither agent lists them without starting.
- The three points under [Needs a decision in Phase 1](#needs-a-decision-in-phase-1) are settled: Sente asks for trust itself and passes it to Codex for one session, the labels say when a permission is permanent, and the chat says when the user's own Claude rules allow everything.

## Phase 2 results

Checked on 2026-12-24 with Claude Code 2.1.358, Codex 0.180.0 and herdr-core 0.1.23. Both agents run in terminals, in the app and in the command line, and a chat can move to one. The [final checks](phase-2-terminals.md#step-9-results) list what was tested and how.

What matters for later phases:

- **Terminals outlive the daemon, and chats do not.** An agent in a terminal keeps working when the daemon or herdr-core's server ends. If the process that holds the terminals ends, the agents end too, but their conversations can be continued.
- **One writer, many viewers.** The daemon keeps the only stream that types and sets the size. Every window watches, so any number of them can show one terminal.
- **Both agents say why they need the user,** through herdr-core. Claude names the command or the question, and Codex only says that it asks for permission. The overview cannot answer for them, so use chats where approvals should be answered there.
- **An agent that asks in plain text shows as idle,** because it has ended its turn. This matters for a lead agent that waits for its workers (Phase 4).
- **Terminals are bytes.** Sente stores no history for them. What a worker did in a terminal is not in the event log.
- **`hc update` changes herdr-core under Sente.** Run `sente probe terminals` after it.

## Phase 3 results

Checked on 2026-12-27 with the same versions as Phase 2, Git 2.52 and `gh` 2.83.2. A session's changes can be seen, committed, pushed and opened as a pull request, in the app and in the command line. The app notifies when an agent needs the user, and scripts can use `sente run`. The [final checks](phase-3-daily-use.md#results-of-part-b-so-far) list what was tested and how. Two points are open: the tests on GitHub have not run yet, and nobody has seen a real notification from macOS yet.

What matters for later phases:

- **Looking never disturbs.** Any number of clients can read a session's changes while its agent uses Git. A lead agent can follow its workers this way.
- **A snapshot names what was seen.** A commit takes it and is refused if a chosen file has changed since. Whoever approves work, a person or a lead agent, approves exactly that state.
- **One step at a time for each session.** A second commit, push or pull request is refused while one runs, so clients do not need to coordinate.
- **`sente run` never answers for the user.** It ends with 3 when the agent needs an answer. A lead agent has to decide what happens then.
- **An agent's own rules count in every mode.** With `Write` allowed in the user's Claude settings, a session that "asks before acting" does not ask before it writes. Do not rely on the mode alone for workers.
- **Notifications come from the app,** so there are none after quitting.

## Open questions

1. Is herdr-core stable enough to depend on? It passed every check of Phases 0 and 2 on Mac in version 0.1.23, also after its server and its holder process were killed. That was a few days of use, and its API is still a preview. Only one module knows it, so `portable-pty` stays possible.
2. How will new Claude Code and Codex versions be tested and adopted?
3. **Answered.** When Claude's auto mode blocks an action in chat mode, does the request reach Sente? A single block is only reported to us (`system/permission_denied`). After 3 in a row, each further action arrives as a normal approval request. The limit of 20 in total was not tested.
4. Will unattended runs need an API key instead of a subscription? Settle this before Phase 4.
5. Can Sente be shared under both companies' login rules? Settle this before sharing.

## Reference code

- [T3 Code](https://github.com/pingdotgg/t3code) (MIT): chat only. See `docs/internals/03_providers.md` and `apps/server/src/orchestration-v2/Adapters/`.
- [Orca](https://github.com/stablyai/orca) (MIT): chat and terminal. See `src/main/claude/`, `src/main/codex/` and `src/main/agent-hooks/README.md`.

Both are far larger than this project needs. T3 Code's two main adapters are about 29,600 lines. Use them to look up edge cases, not as a template. If you copy code, keep the license notice.
