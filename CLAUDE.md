# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Sente is a native desktop control plane for running several AI coding agents (Claude Code and Codex first) from a single workspace, across several repositories at once. Mac comes first, then Windows. Agents on remote Linux machines come later.

**Phases 0, 1 and 2 are done:** a daemon that owns the sessions, a command-line client, and the Mac app with the overview, the chat, the agents' own terminals, new sessions, and closing and quitting. **Phase 3 (changes, pull requests, notifications and scripts) is in progress.**
- `internal/handoffs/sente-agent-control-plane.md`: the design reference, with goals, decision status, protocol notes, Phase 0 results, phases and open questions.
- `internal/handoffs/phase-0-connections.md`: the original Phase 0 plan.
- `internal/handoffs/phase-1-daemon-chat-overview.md`: the Phase 1 plan and its results.
- `internal/handoffs/phase-2-terminals.md`: the Phase 2 plan and its results.
- `internal/handoffs/phase-3-daily-use.md`: the approved Phase 3 plan, with its steps and checks.

Read the relevant handoff before starting work. Topics marked "Decided" are settled. Raise it with the user if results contradict one. Each phase needs the user's go-ahead.

## Commands

```sh
cargo test                                      # all tests
cargo test <name>                               # tests whose name contains <name>
cargo clippy
cargo check --target x86_64-pc-windows-msvc     # Windows portability

cargo run -- probe claude                       # nine checks against the real agent; also: probe codex
cargo run -- probe codex --only 3,4 --record <folder>
cargo run -- probe terminals                    # eight checks against the installed herdr-core, without turns
cargo run -- chat claude --mode ask             # start a session through the daemon. In a terminal: --terminal
cargo run -- run claude "<prompt>"              # one prompt, and the result as JSON. Continue a session: run <id> "<prompt>"
cargo run -- ls                                 # also: open <id>, move <id>, stop <id>, remove-worktree <id>
cargo run -- changes <id>                       # also: commit <id>, push <id>, pull-request <id>
cargo run -- daemon stop                        # do this after changing the daemon, or the old one keeps running
```

In `app`, with `pnpm`:

```sh
pnpm install
pnpm tauri dev                                  # the app, reloading as you edit
pnpm tauri build                                # writes target/release/bundle/macos/Sente.app
pnpm test                                       # also: pnpm check (Biome), pnpm fix, pnpm tsc
cargo clippy -p sente-app                       # also: cargo test -p sente-app. The other cargo commands leave the app out
```

`probe` and `chat` run real agents and spend the user's plan usage. They are not part of `cargo test`. Probes delete their own sessions from Codex's history when they end (`codex_history.rs`). After changing an adapter, run the probe for that agent. After changing `herdr.rs`, or after `hc update`, run `probe terminals`.

Set `SENTE_DATA_DIR` to a scratch folder to try the daemon without touching the user's own sessions. The daemon's tests do this, and play recordings through `crates/daemon/test-helper`. They must never be able to find the real agents, the real `hc` or the real `gh`. `test-helper/core.rs` stands in for herdr-core. Remotes in tests are local folders. `.github/workflows/test.yml` runs all tests on a Mac and the compile check on Windows, for every pull request. That Mac is slow, so a test must not depend on speed. To try that here, run the test program from `target/debug/deps` with `taskpolicy -b` and `--test-threads 3`.

`cargo test` also writes `app/src/daemon/api.ts` from the Rust types in `crates/core/src/api.rs`. Commit both together. Don't run `pnpm tsc` at the same time, because the file is incomplete for a moment.

## Architecture

```
UI (React + TypeScript, in Tauri)   CLI   lead agent (later, through an MCP server)
        \                            |     /
         one daemon protocol, the same for local and remote
                             |
Daemon (Rust): owns agent processes, sessions, numbered event log, files, Git
        |-- Claude adapter   -> `claude`, JSON lines over stdin/stdout
        |-- Codex adapter    -> `codex app-server`, JSON-RPC
        '-- terminals        -> herdr-core, or portable-pty as the fallback
```

Layout: `crates/core` (events, adapters, protocol types), `crates/daemon` (sessions, storage, worktrees, socket) and `crates/cli` (the `sente` program, which is also the daemon). `app/src` is the UI and `app/src-tauri` the window around it, which passes messages between the UI and the daemon and has what is special on a Mac (`mac.rs`).

In the daemon, one task per session (`session.rs`) owns the agent, its open approvals and the clients that show it, so requests never race. `hub.rs` holds what sessions share.

`herdr.rs` is the only module that knows herdr-core. It keeps one stream of its own per terminal, which types and sets the size, and every window only watches. `session/terminal.rs` is the part of the session task for terminals. After `attach_terminal`, a client's connection carries the frames in `crates/core/src/frames.rs` instead of JSON lines.

`changes.rs` reads what a session changed, without touching anything in the repository: it adds the files to a copy of Git's index and stores objects in the daemon's own folder. The result is a snapshot, which names the exact files that a client saw. `publishing.rs` commits, pushes and opens pull requests with the user's own `git` and `gh`. It takes a snapshot, and refuses if a chosen file changed since. Run programs that can run the user's hooks through `programs.rs`: a hook can leave something running that keeps the output open, and a killed Git leaves its lock behind.

In `core`, an adapter (`claude.rs`, `codex.rs`) is a state machine with no I/O: a line comes in, events and replies come out. `Session` does all the I/O. This is what lets `tests/replay.rs` run recorded sessions through the adapters.

In the UI, `daemon/connection.ts` holds everything the daemon has said, and components only show it. `chat/log.ts` turns a session's events into what its chat shows, and `new-session/choices.ts` decides what a new session starts with. In `terminal/`, `emulator.ts` is xterm.js without a page, so that tests can use it, and `screen.ts` puts it into the window. herdr-core answers what programs ask, so a window must only pass on what the user types. Everything without ⌘ goes to the agent, also clicks, so the app's own shortcuts and links need ⌘. `widths.ts` counts characters like herdr-core, so compare the two again when a new herdr-core has a newer Unicode. The page cannot write to the clipboard reliably, so `copy` in `mac.rs` does. `session-view.tsx` holds the views of the open session. A hidden chat stays in a React `<Activity>`, so it keeps its place. In `changes/`, `watch.ts` keeps the list of changed files up to date and `patch.ts` reads Git's format. Lines are drawn only near the visible part, so `rows.ts` must know how tall the others are, or the page jumps. `steps.ts` decides what can be committed, pushed or opened as a pull request, and what each step says. `use-steps.ts` does it. It asks the server only when the user opens the changes or the branch has new commits, because each question can make a key manager ask the user something. In `notifications/`, `notices.ts` says which change of a session's state is worth a notification, and `notifier.ts` shows and withdraws them unless the user is looking at that session. A notification has the title and the state only, never a command or a reason, because it can appear on a locked screen. `mac/notifications.rs` passes them to macOS, which allows them only for the built app, not for `pnpm tauri dev`. Only `shell.ts` knows about Tauri. The window loads nothing but the UI, and opens links in the browser. Tests run in plain Node, without a browser, so they cannot see layout. Check new layouts in the Mac app itself: it draws with WebKit, which differs from Chrome. A dialog that Chrome drew correctly was 2 pixels high there.

Raise `PROTOCOL_VERSION` when an older client or daemon could not understand a change. New fields in stored types need `#[serde(default)]`, unless they are an `Option`.

Rules that shape most changes:
- **Every client uses the same protocol.** Nothing is possible only from the UI, and orchestration is a client of the daemon, not part of it.
- **The UI never reads the disk.** Files, Git and agent logins stay on the daemon's machine. It lists folders for the UI, so there is no native folder dialog. Every session and its paths belong to a host.
- **Adapters declare capabilities.** The UI reads those flags, never the agent's name. Pass each agent's own approval options through unchanged, and keep the original message with every event.
- **Nothing moves under the pointer.** Someone who is answering requests must never hit the next one by accident. An answered card keeps its place and size until the pointer and the focus have left the cards. React learns that the pointer left only from the element under it, so nothing that comes and goes, such as a `::before`, may take the pointer.
- **Never imitate a permission mode** by auto-answering approvals. Use each agent's own controls.
- **Agents outlive the app.** Closing the window hides the app, and quitting asks only if an agent is at work. The daemon ends by itself 10 seconds after the last client and agent are gone.
- **Chat and terminal are different interfaces.** Chat produces events and terminals produce bytes. A chat can move to the terminal, but not back.
- **Only one process writes to a session at a time.**
- **For orchestrated workers, Sente does the Git writes,** because the Codex sandbox blocks commits in worktrees. It never pushes to the default branch, force-pushes or merges.
- **Sente launches the user's own unmodified `claude` and `codex`** and never reads or stores their credentials.
- **The daemon listens only on a user-only socket or named pipe,** because it can run commands.

## Working with the agents

- Agents get the environment of the user's login shell, never the daemon's own. Look programs up with `Environment::find`, because the wrapper crates search this process's `PATH`.
- An agent's own rules count in every mode. If the user's Claude settings allow a tool, a session in mode `ask` does not ask for it. A test that needs an approval puts `permissions.ask` into `.claude/settings.json` of its throwaway repository.
- When Sente or a probe launches an agent, clean its environment first. A `claude` started from inside a Claude Code session inherits that session's ID and messaging token. The Phase 0 handoff lists the variables.
- Do not use `claude --bare`. It ignores the subscription login.
- Test agents only in throwaway repositories, and test herdr-core only in a separate `HC_SESSION`.
- Remove account details from recorded sessions before saving them as test fixtures. `probe --record` does this, but read a new recording before adding it to `crates/core/tests/recordings`.
- Codex saves every folder it opens as trusted in `~/.codex/config.toml`, unless it is given a trust level. The adapter gives one for that session only.
- Agents reuse request IDs after a restart. Adapters make them unique, so that an old answer cannot reach a new request.
- Claude Code, Codex and the crates that wrap them change weekly. Recheck version-specific behavior against the installed version.

## Splitting work on this repo into sessions

This is about developing Sente, not how Sente runs its own workers.

For independent tasks that deserve their own session:
- Propose the split and wait for my OK. Max 3 at once, never two on the same files.
- Commit what the session needs first. It works in a new worktree, which has only committed files.
- Local: `claude --bg --name "<slug>" --permission-mode auto "<task>"`
- Cloud: only once the repo has a remote, and only for work that doesn't need the Mac, Codex or herdr-core. Push the branch, then `claude --cloud "<task>"`.
- New sessions can't see this conversation. Include the goal, relevant files, constraints, what "done" means, and that it is a launched session.
- Launched sessions may commit to their own branch. They must not push, merge or launch more sessions.
- Only one session at a time may run `sente probe` or herdr-core tests.
- Track local sessions with `claude agents --json --all`. "blocked" means it needs me.
