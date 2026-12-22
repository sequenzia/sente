# Sente: Agent Control Plane

## Start here

Read this file, then start with **Phase 0** (below): a small Rust command-line program that proves the Claude Code and Codex connections work. Do not build any UI until Phase 0 passes.

Versions and behavior below were checked on 2026-12-19. These tools change weekly, so recheck anything version-specific before relying on it.

## Goal

A personal side project: a simple version of something like [Orca](https://github.com/stablyai/orca), limited to the fundamentals of running coding agents.

**Must have**
- Run Claude Code and Codex.
- A structured **chat mode**: the app draws its own UI from typed events.
- A **terminal mode**: the agent's real terminal UI.
- Windows and Mac desktop support.

**Later**
- Antigravity.
- Remote Linux machines.

**Out of scope for now:** account switching, mobile apps, agents managing other agents, a built-in browser, Linux desktop builds.

## Status of decisions

| Topic | Status |
|---|---|
| Agents: Claude Code and Codex first | Decided |
| Both chat and terminal modes | Decided |
| Windows and Mac first, remote Linux later | Decided |
| Rust for the backend | Strong preference |
| Tauri for the desktop shell | Leaning; Electron is the fallback |
| Separate daemon that owns the agents | Suggested |
| `claude-codes` behind our own adapter | Suggested |
| herdr-core for terminals | Suggested; needs a trial |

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
- `cli`: the Phase 0 test program, later a debugging tool.
- `app`: a thin Tauri client. The UI is TypeScript, with xterm.js for terminals.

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
    // AgentEvent: text, tool call, approval request, turn end, error
}
```

Terminals need a separate interface because they produce bytes, not events.

### Session record

Store at least: our session ID, host ID, provider, mode, working folder, native session ID, agent version.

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
- If the app is ever given to others, [Anthropic's rules](https://code.claude.com/docs/en/legal-and-compliance) say developers should use API keys. They cannot offer Claude.ai login or route requests through users' plans. Recheck before sharing.

## Codex

- Chat mode uses `codex app-server`: JSON-RPC, one message per line over stdin/stdout. [Docs](https://developers.openai.com/codex/app-server).
- Main calls: `initialize`, `thread/start`, `thread/resume`, `thread/fork`, `turn/start`, `turn/steer`, `turn/interrupt`.
- Main events: `item/started`, `item/agentMessage/delta`, `item/completed`, `turn/completed`.
- Approvals arrive as requests: `item/commandExecution/requestApproval`, `item/fileChange/requestApproval`, `item/permissions/requestApproval`.
- Generate types that match the installed version: `codex app-server generate-json-schema --out ./schemas` (or `generate-ts`).
- `codex-codes` (same author and license as `claude-codes`) wraps this in Rust.
- One app-server can serve many threads. T3 Code and Orca both share servers between chats.

## Terminal mode

**First choice to try: [herdr-core](https://github.com/herdrdev/herdr-core) (`hc`)**
- Apache-2.0, written in Rust, v0.1.23, API marked as preview. Pin a version.
- Keeps terminals alive after the app closes, and has a JSON-RPC API over a Unix socket or Windows named pipe.
- Supports remote machines over SSH.
- Prebuilt for Mac and Linux (x86_64 and ARM) and Windows (x86_64 only).

**Fallback:** `portable-pty`. Terminals then live only as long as our daemon.

**Agent status:** Claude Code and Codex both report status through OSC 7501, a terminal status protocol. According to Orca's notes, Claude Code only sends it after the terminal answers a probe, and Codex reports state only, with no reason for being blocked. Hooks are the richer option, for later.

## Switching between chat and terminal

Only one process should write to a session at a time. Stop the chat process, then run `claude --resume <id>` or `codex resume <id>` in a terminal. Orca avoids the conflict by opening a copy instead.

Finding the session ID in terminal mode:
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

### Phase 0: prove the connections (no UI)

Build one Rust CLI program. Test on both Windows and Mac.

**Claude Code**
1. Start `claude`, send `initialize`, and print the models and account.
2. Send a prompt and stream the reply.
3. Trigger an approval. Allow one and deny one.
4. Interrupt a running turn, then send another prompt in the same session.
5. Exit, restart, resume by ID, and confirm it remembers the conversation.
6. Confirm it uses the subscription login, not an API key.
7. Stop the agent while it is running a command, and confirm no child processes remain. On Windows, use a Job Object.

**Codex:** repeat the same steps through `codex app-server`.

**Terminals**
1. Start both agents in herdr-core, detach, reattach, and check the display.
2. Check that status arrives for both agents.
3. Resume a chat session in a terminal, then go back to chat.

**Pass:** every step works on both systems, and one event type covers both agents without agent-specific hacks.
**Reconsider:** if Claude approvals or interrupts are unreliable from Rust, use the Node fallback. If herdr-core falls short, use `portable-pty`.

### Phase 1: daemon and chat UI
- Move the Phase 0 code into `core` and `daemon`. Store sessions and numbered events, for example in SQLite.
- Build a basic chat UI: streaming text, tool calls, approvals, stop and resume.
- Keep pending approvals in the daemon, so a UI restart does not lose them.
- Support Claude and Codex together before polishing.

### Phase 2: terminal mode
- Show terminals with xterm.js.
- **Tauri check:** run a long streaming chat next to several busy terminals on a Mac. If it stutters, switch to Electron.

### Phase 3: make it useful
- Switch a session between chat and terminal.
- One Git worktree per session, with a diff view.
- Worktrees prevent file conflicts but are not a sandbox. Default to asking for approval, not full access.

### Phase 4: later
- Remote Linux daemon over SSH.
- Antigravity.

## Open questions

1. What is the project called, and will it ever be shared? Sharing changes the Claude login rules.
2. Is herdr-core stable enough to depend on?
3. Which UI framework should the web app use?
4. Should switching modes move the session or copy it?
5. How will new Claude Code and Codex versions be tested and adopted?

## Reference code

- [T3 Code](https://github.com/pingdotgg/t3code) (MIT): chat only. See `docs/internals/03_providers.md` and `apps/server/src/orchestration-v2/Adapters/`.
- [Orca](https://github.com/stablyai/orca) (MIT): chat and terminal. See `src/main/claude/`, `src/main/codex/` and `src/main/agent-hooks/README.md`.

Both are far larger than this project needs. T3 Code's two main adapters are about 29,600 lines. Use them to look up edge cases, not as a template. If you copy code, keep the license notice.
