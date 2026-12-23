# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Sente is a native desktop control plane for running several AI coding agents (Claude Code and Codex first) from a single workspace, across several repositories at once. Mac comes first, then Windows. Agents on remote Linux machines come later.

**There is no code yet.** The repository holds the design and the plan for the first phase:
- `internal/handoffs/sente-agent-control-plane.md`: the design reference, with goals, decision status, protocol notes, phases and open questions.
- `internal/handoffs/phase-0-connections.md`: how to do Phase 0, the current step.

Read the relevant handoff before starting work. Topics marked "Decided" are settled. Raise it with the user if results contradict one. Each phase needs the user's go-ahead.

## Commands

These apply once Phase 0 creates the Cargo workspace. Update this section when it exists.

```sh
cargo test                                      # all tests
cargo test <name>                               # tests whose name contains <name>
cargo clippy
cargo check --target x86_64-pc-windows-msvc     # Windows portability; there is no CI yet
```

`sente probe claude` and `sente probe codex` (planned) run real agents and spend the user's plan usage. They are not part of `cargo test`.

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

Planned layout: `core` (events, adapters, no UI code), `daemon`, `cli`, `app`. Phase 0 creates only `crates/core` and `crates/cli`.

Rules that shape most changes:
- **Every client uses the same protocol.** Nothing is possible only from the UI, and orchestration is a client of the daemon, not part of it.
- **The UI never reads the disk.** Files, Git and agent logins stay on the daemon's machine. Every session and its paths belong to a host.
- **Adapters declare capabilities.** The UI reads those flags, never the agent's name. Pass each agent's own approval options through unchanged, and keep the original message with every event.
- **Never imitate a permission mode** by auto-answering approvals. Use each agent's own controls.
- **Chat and terminal are different interfaces.** Chat produces events and terminals produce bytes. A chat can move to the terminal, but not back.
- **Only one process writes to a session at a time.**
- **For orchestrated workers, Sente does the Git writes,** because the Codex sandbox blocks commits in worktrees. It never pushes to the default branch, force-pushes or merges.
- **Sente launches the user's own unmodified `claude` and `codex`** and never reads or stores their credentials.
- **The daemon listens only on a user-only socket or named pipe,** because it can run commands.

## Working with the agents

- When Sente or a probe launches an agent, clean its environment first. A `claude` started from inside a Claude Code session inherits that session's ID and messaging token. The Phase 0 handoff lists the variables.
- Do not use `claude --bare`. It ignores the subscription login.
- Test agents only in throwaway repositories, and test herdr-core only in a separate `HC_SESSION`.
- Remove account details from recorded sessions before saving them as test fixtures.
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
