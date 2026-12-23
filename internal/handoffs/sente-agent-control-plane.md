# Sente: Agent Control Plane

## Start here

**The design is agreed.** This file is the design reference. The next step is **Phase 0**, a small Rust command-line program that proves the Claude Code and Codex connections work. To work on it, start from [phase-0-connections.md](phase-0-connections.md). Do not build any real UI until Phase 0 passes.

Versions and behavior below were checked on 2026-12-19, and some again on 2026-12-22 where noted. These tools change weekly, so recheck anything version-specific before relying on it.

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
| Close keeps agents running, quit asks, reboot offers resume | Decided 2026-12-22; may be simplified at first |
| Remote means agents on another machine, controlled from the Mac | Decided 2026-12-22 |
| First workflow: issue to reviewed PR, run by a lead agent | Decided 2026-12-22 |
| Agents work autonomously within limits and ask only when necessary | Decided 2026-12-22 |
| React with TypeScript for the UI | Decided 2026-12-22 |
| Rust for the backend | Strong preference |
| Tauri for the desktop shell | Leaning; Electron is the fallback |
| Separate daemon that owns the agents | Suggested |
| `claude-codes` behind our own adapter | Suggested |
| herdr-core for terminals | Suggested; needs a trial |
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

States: working, needs you (approval or question), idle, usage limit reached, interrupted, failed, moved to terminal.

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
| After repeated blocks | Goes back to prompting | Interrupts the turn |
| Network | Allowed, subject to the classifier | Off by default |
| Committing in a worktree | Not tested | Blocked by the sandbox, so it needs an approval |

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

**Not tested:** a real conversation, a real approval, interrupting a running turn, or resuming, because there was no login. None of it has been tried from Rust.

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

**First choice to try: [herdr-core](https://github.com/herdrdev/herdr-core) (`hc`)**
- Apache-2.0, written in Rust, v0.1.23, API marked as preview. Pin a version.
- Keeps terminals alive after the app closes, and has a JSON-RPC API over a Unix socket or Windows named pipe.
- Supports remote machines over SSH.
- Prebuilt for Mac and Linux (x86_64 and ARM) and Windows (x86_64 only).

**Fallback:** `portable-pty`. Terminals then live only as long as our daemon.

**Agent status:** Claude Code and Codex both report status through OSC 7501, a terminal status protocol. According to Orca's notes, Claude Code only sends it after the terminal answers a probe, and Codex reports state only, with no reason for being blocked. Hooks are the richer option, for later.

## Opening a chat in the terminal

This is one-way: a chat can move to the terminal, but not back.

1. Interrupt any running turn and stop the chat process. Only one process should write to a session at a time.
2. Run `claude --resume <id>` or `codex resume <id>` in a terminal, in the same folder.
3. Make the chat read-only and show that it continued in the terminal.

Because nothing returns to chat, Sente does not need to import terminal history. Its own event log is enough to show past chats.

Warn before moving if the agent has background work running, such as a dev server. T3 Code's notes say it ends with the agent process.

Sessions started in terminal mode still need their ID, so they can be resumed after a reboot:
- Claude: choose it at launch with `--session-id <uuid>`.
- Codex: no equivalent flag is known. Use a hook, or look up the newest thread for that folder.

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

## Open questions

1. Is herdr-core stable enough to depend on? Phase 0 should answer this.
2. How will new Claude Code and Codex versions be tested and adopted?
3. When Claude's auto mode blocks an action in chat mode, does the request reach Sente? The docs do not say. Phase 0 should answer this.
4. Will unattended runs need an API key instead of a subscription? Settle this before Phase 4.
5. Can Sente be shared under both companies' login rules? Settle this before sharing.

## Reference code

- [T3 Code](https://github.com/pingdotgg/t3code) (MIT): chat only. See `docs/internals/03_providers.md` and `apps/server/src/orchestration-v2/Adapters/`.
- [Orca](https://github.com/stablyai/orca) (MIT): chat and terminal. See `src/main/claude/`, `src/main/codex/` and `src/main/agent-hooks/README.md`.

Both are far larger than this project needs. T3 Code's two main adapters are about 29,600 lines. Use them to look up edge cases, not as a template. If you copy code, keep the license notice.
