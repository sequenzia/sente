# Phase 0: prove the connections

Written 2026-12-22. **Built the same day.** The results are in [sente-agent-control-plane.md](sente-agent-control-plane.md#phase-0-results). The rest of this file is the original plan and is kept for reference.

## Start here

Sente is a desktop control plane for running several coding agents at once. Phase 0 is a small Rust command-line program, on Mac, that proves we can drive Claude Code and Codex reliably. It has no daemon, database or real UI.

1. Read this file. It covers how to do Phase 0.
2. Read [sente-agent-control-plane.md](sente-agent-control-plane.md). It is the design reference: goals, decisions, protocols, and the numbered checks under "Phase 0".
3. Start at step 1 below.

**Where approval stands:** the user accepted the design and reviewed this plan, then asked to start it in a new session. They did not comment separately on the dependencies or on spending plan usage. If their first message does not cover both, ask once before adding dependencies or running real turns.

The design decisions are settled, so do not reopen them unless Phase 0 results contradict one.

## What to build

A Cargo workspace with two crates:
- `crates/core`: shared events, capability flags, the two adapters, process handling.
- `crates/cli`: the `sente` binary.

Commands:
- `sente probe claude` and `sente probe codex`: run the checks and print pass or fail for each.
- `sente chat <agent>`: try a session by hand.

Do not create `daemon` or `app` crates yet.

### Dependencies

| Crate | Use |
|---|---|
| `tokio`, `serde`, `serde_json`, `clap`, `anyhow`, `uuid` | General |
| `libc` | Stop a whole process group on Mac |
| `claude-codes` `=2.1.355` | Claude message types and launch command |
| `codex-codes` `=0.169.44` | Codex message types and launch command |

Also run `rustup target add x86_64-pc-windows-msvc`, for `cargo check` only. Ask before adding anything else.

## Steps

1. **Process handling.** Start each agent in its own process group, so stopping it also stops its children. Clean the environment it inherits (see below). Test with dummy processes before using a real agent.
2. **Shared events.** Define the event types, capability flags and adapter interface. Every event keeps its original message.
3. **Claude adapter.** Pass checks 1 to 9 in the design doc.
4. **Codex adapter.** Pass the same nine checks.
5. **Compare the two.** Fix the shared types wherever one agent does not fit.
6. **Terminals.** Checks 1 to 3 under "0c" in the design doc. The user confirms by eye that the display is right after reattaching.
7. **Tauri check.** Check 4 under "0c". Build it in a throwaway folder, not in this repository, and measure dropped frames.
8. **Write up the results.** Update the design doc: what passed, what failed, and any open question now answered.

**Stop and talk to the user:**
- After step 3, if Claude approvals or interrupts are unreliable. The fallback is the official SDK in a small Node process.
- After step 6, if herdr-core falls short. The fallback is `portable-pty`.
- After step 7, if rendering stutters. The fallback is Electron.

## How to test

- Record real sessions as JSON lines and replay them as automated tests. Remove emails, organization names, account IDs and tokens before saving a recording in the repository.
- Agents work only in throwaway repositories, never in this one or the user's other projects.
- Use the smallest suitable models and short prompts, because the checks spend the user's Claude and ChatGPT plan usage.
- For the "blocked action" check, ask the agent to force-push to a local dummy remote. Claude's docs list force push as blocked by default.
- Run `cargo test`, `cargo clippy` and `cargo check --target x86_64-pc-windows-msvc` after each step. The repository has no Git remote, so there is no CI yet.

## The machine, as checked on 2026-12-22

| Item | State |
|---|---|
| Mac | Apple silicon |
| Rust | 1.94.1, Mac target only |
| Claude Code | 2.1.356, signed in with a Max subscription |
| Codex | 0.179.0, reports "Logged in using ChatGPT" |
| herdr-core (`hc`) | 0.1.23, already running, with no terminals open |

## Things that will catch you out

### Environment variables

Checked from inside a Claude Code session that appears to have been started by Orca. An agent launched from there inherits all of these:
- **From the parent Claude session:** `CLAUDECODE`, `CLAUDE_PID`, `CLAUDE_CODE_SESSION_ID`, `CLAUDE_CODE_CHILD_SESSION`, `CLAUDE_CODE_ENTRYPOINT`, `CLAUDE_CODE_MESSAGING_SOCKET`, `CLAUDE_CODE_MESSAGING_TOKEN` and others. Remove them, or the probe is not testing a normal session. The `claude-codes` option `allow_recursion` removes only `CLAUDECODE`.
- **From Orca:** `ORCA_CLAUDE_CONFIG_DIR` and similar.
- **Possibly the user's own settings:** `CLAUDE_CODE_SUBAGENT_MODEL`, `CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS`. Find out where they come from before removing them.
- **`OPENAI_API_KEY` and `OPENAI_BASE_URL` are both set.** Codex reports a ChatGPT login, but it is not confirmed that the app-server ignores these. Check with `account/read`. If it uses the key, runs could be billed to the API.

Print variable names only, never values.

### Claude Code

- Set the mode explicitly. `claude -p` starts in Manual mode. The default for Sente is `--permission-mode auto`; use Manual for the approval check.
- According to the docs, auto mode goes back to prompting after 3 blocks in a row or 20 in total. They do not say whether those prompts reach a program like ours. Check 8 answers this.
- According to the docs, SIGTERM leaves the turn unfinished and stops running Bash commands. Interrupt first, then stop.
- `claude auth status --json` includes the user's email. Read only `authMethod` and `subscriptionType`.

### Codex

- Pass these to `thread/start`: `cwd`, `model`, `approvalPolicy` (`on-request`), `sandbox` (`workspace-write`) and `approvalsReviewer` (`auto_review`). Use `user` as the reviewer for the approval check, so requests reach us.
- Command approvals accept `accept`, `acceptForSession`, `decline`, `cancel`, or an object that adds a rule. `decline` continues the turn and `cancel` also stops it.
- Questions arrive as `item/tool/requestUserInput`, which is marked experimental.
- Get the exact message formats with `codex app-server generate-json-schema --out <folder>`.
- **Committing in a worktree is blocked by the sandbox.** Tested with no model call: `codex sandbox -c sandbox_mode='"workspace-write"' -- git commit ...` in a linked worktree fails to create `index.lock`, and network requests fail too. For check 9, the open question is what the live agent does next.

### The two crates

- Both builders have `build_command()`, which returns the launch command without running it. Use it to set the process group and environment, then start the process ourselves.
- Both have `RawAsyncClient::new(child)`, which sends and receives raw lines. Read raw lines and parse them ourselves, so the original message is always kept.
- `claude-codes` 2.1.355 is one version behind the installed Claude Code. `codex-codes` 0.169.44 was tested against the installed Codex 0.179.0.

### herdr-core

- Do not touch the user's running instance. Set `HC_SESSION` to a test name, and point `XDG_STATE_HOME` and `XDG_CONFIG_HOME` at a test folder. Keep that path short, because Unix socket paths have a length limit.
- `hc schema` prints the API. Simple calls are JSON-RPC, one message per line. Attaching to a terminal needs its binary "framed mode", described in `schema/README.md` in its repository.
- Recording an attached terminal's output gives you the data for the Tauri check.

## Done when

Every check passes on Mac, one shared event model covers both agents, and the design doc records the results. Then stop. Phase 1 needs its own plan and the user's go-ahead.
