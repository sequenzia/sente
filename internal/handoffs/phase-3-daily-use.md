# Phase 3: useful every day

Written and approved by the user on 2026-12-24, with all nine [recommendations](#decisions).

## Start here

Phase 3 closes the gap between "the agent is done" and "the work is in a pull request". You see what an agent changed, commit it and open a pull request without leaving Sente, and hear from Sente when an agent needs you. Scripts can use Sente too.

1. Read this file. It covers how to do Phase 3.
2. Read [sente-agent-control-plane.md](sente-agent-control-plane.md) for the design, mainly "Worktrees" and "Permissions and autonomy".
3. Stop where the steps say so. Part B does not start until the user has tried Part A.

Already decided, and not open again: the daemon does all Git work, so the UI never touches the disk. Every client uses the same protocol. Only the user merges.

## Decisions

| # | Question | Recommendation | Why |
|---|---|---|---|
| 1 | What counts as a session's changes? | Everything since it started: commits, open changes and new files. In a folder that several sessions share, say that others' changes are included | Agents often commit by themselves, so open changes alone would miss work |
| 2 | What gets committed? | All changed files. Whole files can be left out, parts of a file cannot | Enough for most work, and simple |
| 3 | When? | Only while the agent is idle, with the user's own Git, hooks and signing | A commit during a turn would catch half-finished work |
| 4 | Who writes the message? | Sente fills in the session's title, and the user edits it | Asking the agent would cost a turn |
| 5 | How do pushes and pull requests work? | Through the user's own `git` and `gh`, after the user has seen the title and the text. Never push to the default branch, force-push or merge | Sente stores no GitHub login, as with the agents |
| 6 | When does Sente notify? | When an agent needs the user, fails or finishes, unless the user is looking at that session. A click opens the session. The notification shows the title and the state only, and cannot approve anything | A command could be private, and notifications appear on a locked screen. Approving needs the full request in view |
| 7 | What can scripts do? | `sente run` sends a prompt, waits, and prints the result as JSON. If the agent needs an answer, it ends with an exit code of its own | Never answer for the user |
| 8 | How are changes drawn? | By our own code, without syntax colors at first | No new package, and full control over large files |
| 9 | Where do the tests run? | On GitHub for every pull request: all tests on a Mac, and the compile check for Windows | So far they only run by hand |

### Dependencies

- New Rust crate, only on Mac: `objc2-user-notifications`. Tauri's own notification plugin does not tell the app about clicks.
- Needed on the user's machine for pull requests: `gh`, logged in. Everything else works without it.

## What was tested for this plan

Checked on 2026-12-24 with Git 2.52 in a throwaway repository with 6,000 files.

| Question | Result |
|---|---|
| Can we show new files without changing the agent's index? | Yes. `git diff` alone leaves them out. With a copy of the index as `GIT_INDEX_FILE`, `git add -A` and `git diff --cached` show them, and the real index stays the same. 0.02 s |
| Does reading work while the agent's Git holds the lock? | Yes. Committing does not, and Git says why |
| What happens to a push that needs a password? | With `GIT_TERMINAL_PROMPT=0` it fails at once and says why |
| Does Sente know where a session started? | No. The starting commit is not stored |
| Can the Dock icon show a number? | Yes, Tauri can do it |
| How is the app signed? | Only for this Mac (ad hoc), without a certificate. Whether macOS allows it to notify is open, see step 1 |

## What to build

### Daemon

- **Starting commit:** stored with each new session. Sessions from before use the point where their branch left the default branch, and the last commit if there is none.
- **Reading never disturbs the agent.** Use a copy of the index and `--no-optional-locks`.
- **Limits:** list every file, but send the content of one file at a time, and only up to a size that the window can draw. Binary files show their size only.
- **Default branch:** ask the remote's `HEAD`, then `gh`. If neither knows it, refuse to push instead of guessing.
- **Push** names the branch on both sides, so that a different upstream setting cannot send it to another branch.
- **Commit** takes exactly the files that the user saw. If one has changed since, refuse and show the changes again.
- Commands that wait for a server get a time limit, and never a chance to ask for a password.

### Protocol

New requests for the list of changes, one file's changes, commit, push and pull request. This raises `PROTOCOL_VERSION`. The daemon answers what is possible for a session, so the UI and the command line only show it.

### App

- The changes belong to a session and are one click away from its chat or its terminal.
- Committing, pushing and opening a pull request are separate steps. Each says exactly what it will do, and where.
- The app notifies, not the daemon, because macOS only allows it for apps. So there are none after quitting.

## Steps

Run `cargo test`, `cargo clippy`, the Windows check (without `app`) and the UI tests after each step.

**Part A: the daemon and the command line**

1. **Open questions.** Whether macOS allows notifications from an app without a certificate, whether that survives a rebuild, and how large a file WebKit can draw. **Stop if an answer contradicts this plan.**
2. **Automatic tests on GitHub.**
3. **Changes.** The starting commit, the list, and one file at a time.
4. **Commit, push and pull request.** The automated tests use a local folder as the remote and a stand-in for `gh`, so that they can never reach GitHub. Ask the user before one real try in a private throwaway repository.
5. **Command line.** `sente run`, and commands for the changes, commit and pull request.

**Stop and show the user:** a small task from prompt to pull request, from the command line only.

**Part B: the app**

6. **Mock-up of the changes view.** **Stop, and let the user choose.**
7. **The changes view,** for chats and terminals.
8. **Commit, push and pull request in the app. Stop and show the user.**
9. **Notifications,** and the number of waiting sessions on the Dock icon.
10. **Final checks and write-up.** Run the checks below with real agents and record the results in the design doc.

## Results of Part A

Built and checked on 2026-12-24 with Git 2.52, `gh` 2.83.2, and the installed Claude Code and Codex.

**Step 1, open questions**

| Question | Result |
|---|---|
| Does macOS allow notifications from an app without a certificate? | It accepts the app and shows its question, but not for an app in a temporary folder. The first question ended without an answer after 10 minutes. On 2026-12-27 macOS had the app as not allowed and did not ask again, so Sente must say so and point to System Settings. A notification and a click on it are still to be tried |
| Does the permission survive a rebuild? | Open |
| How large a change can WebKit draw? | 20,000 lines at 60 frames a second, after 0.36 s. With `content-visibility: auto` also 60,000 lines, after 0.36 s |

**Step 2, tests on GitHub:** they ran for the first time in step 10.

**Steps 3 to 5** work with stand-ins and a local folder as the remote. A real Claude and a real Codex each went from a prompt to a pushed branch from the command line. `sente run` ended with 3 when a real Claude asked a question. A session from the Phase 1 version shows its changes, and they can be committed. The whole way was also tried once against GitHub, in a private repository: one pull request was opened, a second try only showed it, and a commit on `main` was not pushed. The user did the same from the command line on 2026-12-27, with a real Claude, and it worked.

35 deliberate mistakes were put into a copy of the code to see whether the tests notice. They found gaps in the tests, which are closed now. One mistake stays unnoticed: showing the password from a remote's address, because Git already hides it in its messages.

What we learned:

- A hook can start a program that goes on, such as a server. It keeps Git's output open, so waiting for the end of the output waits for that program. This also affected new worktrees since Phase 1. `programs.rs` waits for Git only.
- A killed Git leaves its lock behind, and one that is asked to stop removes it. After a time limit, Sente asks.
- `git commit --only` takes exact files and leaves what the agent has staged. New files must be known to Git first (`git add --intent-to-add`), and Sente takes that back if the commit fails.
- Sente refuses to push a new branch without commits of its own.
- One test failed once under heavy load, with no answer after 15 seconds. It was only slow, see step 10.

## Results of Part B so far

**Step 6, mock-up:** the user chose version A on 2026-12-27: the changes take the place of the chat, with the files on the left and one file on the right.

**Step 7, the changes view,** built on 2026-12-27 and checked in Chrome and WebKit with stand-in agents:

- The session's header switches between "Chat" or "Terminal" and "Changes". These switches replace the buttons "Read the chat" and "Back to the terminal". The chat keeps its place while it is hidden.
- The list is read when a session opens, when its state changes, when the window gets the focus, and every 3 seconds while the changes are shown and the agent works. It stays as it is while the pointer is on it.
- A list of 5,003 files appears after 0.3 s. A file with 20,000 changed lines appears after 0.7 s and one with 50,000 after 1.6 s, and both scroll at 60 frames a second.
- 28 deliberate mistakes were put into copies of the UI code. The tests notice all of them, one only after a test was added.

What we learned:

- Clients that look often need to know whether anything has changed. The daemon now gives the same state of the files the same snapshot name, also when two clients ask at the same time.
- With `content-visibility: auto`, the page guesses the height of what it has not drawn. A guess of one row per line was wrong for wrapped lines, and the page jumped by up to 2,000 pixels while scrolling. The view now counts the rows from the measured width.

**Step 8, commit, push and pull request in the app,** built on 2026-12-27 and checked in Chrome, in WebKit and in the Mac app itself, with stand-in agents, a local folder as the remote and a stand-in for `gh`:

- A panel below the files has all three steps. The next one stands out, and one that is not possible says why. The panel's height does not depend on its texts, so no button moves. A long message, such as that of a failing hook, lies over the end of the file list.
- Each file that is not committed has a check box. The message and the choice of files are kept while other sessions are open, and are gone after quitting.
- Sente asks the server only when the user opens the changes or the branch has new commits. If the server cannot answer, the user sees why and can ask again.
- The dialog for the pull request says where it goes, who can see it and how many files are not in it. After a failure it stays open with its text.
- Someone who commits sees the result at once, also while the pointer keeps the list as it is.
- 41 deliberate mistakes were put into copies of the UI code. The tests notice all of them, two only after tests were added.

What we learned:

- A native check box loses its box in WebKit while the window is in the background, so Sente draws its own.
- React hears that the pointer left an area only from the element under the pointer. The check mark was a `::before` that disappeared under the pointer, so the list stayed held and showed the old state after a commit.
- Text has different heights in Chrome and WebKit. Rows that are not always drawn need a fixed height.

The user tried it on 2026-12-27.

**Step 9, notifications and the number on the Dock icon,** built on 2026-12-27. Checked in the Mac app with stand-in agents, and with a log in place of macOS. A real notification and a click on it are still to be tried:

- Sente notifies when an agent needs the user, finishes, fails, reaches the usage limit or is interrupted. Each session has at most one notification. It goes away when the user looks at the session, or when its state changes.
- Someone who has the overview in front is looking at every session, so nothing appears then.
- macOS asks the user once, when the first agent is at work. If notifications are off, the overview says so and opens the right page in System Settings.
- The Dock icon shows how many sessions need the user.
- A notification arrives 13 ms after the event, also when the app has been hidden for a while.
- 24 deliberate mistakes were put into copies of the UI code. The tests notice all but one, which only makes it slower.

What we learned:

- Setting the focus does nothing while the app is hidden, for example after closing its window. Bringing it back needs `unhide:`, which also makes it active.
- macOS ends a program without a bundle that asks for the notification center.

**Step 10, final checks,** on 2026-12-27 with Claude Code 2.1.358, Codex 0.180.0, herdr-core 0.1.23, Git 2.52 and `gh` 2.83.2. Neither the agents nor the adapters have changed since Phase 2, so the probes did not run again. Real agents worked in throwaway repositories with local folders as the remote and a stand-in for `gh`. Each check also ran once against something wrong on purpose, and noticed it.

| Check | Result |
|---|---|
| 1. Same as Git's own answer | Passed. A real Claude and a real Codex each made 34 kinds of changes, compared with plain Git in a separate clone. 0.9 s, with 77 MB of new files |
| 2. Looking disturbs nothing | Passed. A real Claude ran 180 Git commands while three clients looked 188 times, and none failed. With a plain `git add` next to it, 67 failed |
| 3. A commit has exactly the chosen files | Passed after two fixes, see below |
| 4. The default branch is never pushed | Passed with other names, with settings that point to it, when it changes in between, and when the server does not say what it is |
| 5. Clear messages, and nothing half done | Passed after two messages were made clearer. A server that never answers is given up after 60 s |
| 6. Pressing twice | Passed. Three at once from several clients, and three clicks in the app, make one commit, one push and one pull request |
| 7. How `sente run` ends | Passed with both agents: finished, failed, killed, interrupted and waiting for an answer. The usage limit was a recorded answer, because it cannot be reached on purpose |
| 8. One notification for each event | Passed in the Mac app with real agents, with a log in place of macOS |
| 9. 20,000 changed lines | Passed in the Mac app: 60 frames a second, shown after 0.6 s |
| 10. Sessions from Phases 1 and 2 | Passed with real sessions from both versions, also one in a terminal that ran on through the upgrade |
| 11. The tests on GitHub fail when a test fails | Passed. A temporary pull request with a test that fails on purpose stopped at exactly that test. The same code without it passed on `main`, but failed once before that, see below |

Found and fixed:

- A commit failed if a file had become a folder with the same name. Git removes such a file by itself when something in the folder is committed, and fails if it is asked to. After any failed commit of this kind, the index had also lost the file.
- A new symbolic link to something that does not exist could not be committed.
- A session in a terminal showed "idle" instead of "interrupted" if the daemon was told to stop right after it had started, before it had found the terminal again. GitHub's slower Mac found this one.
- Tests that depended on speed. One read a state from before its prompt, two gave the daemon less than a second to live, and the limit for an answer was too short for a busy computer.
- Without a login, Git only said "unable to get password from user". Sente now says what to do, and names the server that did not answer.

What we learned:

- **An agent's own rules count in every mode.** If the user's Claude settings allow `Write` or `Bash` in general, a session that "asks before acting" does not ask for them. Checks that need an approval put `permissions.ask` into the settings of the throwaway repository.
- **The state "idle" does not mean that a turn is over.** A client reads a queue of changes, so it can still meet the one from before its prompt.
- `taskpolicy -b` runs a test program on the slow cores only. With `--test-threads 3`, it comes close to GitHub's Mac.

Still open: a real notification with a click on it, and whether its permission survives a rebuild.

## Checks

For each one, first show that the check can fail.

1. The changes match Git's own answer for new, deleted, renamed, binary and very large files, and for names with spaces, accents and line breaks.
2. Looking at changes leaves the index, the status and a running agent's Git alone.
3. A commit has exactly the chosen files. A file that changed in between is noticed.
4. Pushing to the default branch is refused, also when the branch has another name on GitHub, or an upstream setting points there.
5. A failing hook, a missing login, a missing `gh` and no network give a clear message, and nothing is half done.
6. Pressing the button twice makes one commit and one pull request.
7. `sente run` ends with the right code when the agent finishes, fails, needs an answer or reaches the usage limit.
8. Each event gives exactly one notification, and none for the session in view. No command appears in one.
9. A file with 20,000 changed lines keeps the window at 60 frames a second.
10. Sessions from Phases 1 and 2 still open and show their changes.
11. The tests on GitHub fail when a test fails.

## Not in Phase 3

- Comments on single lines, and sending them to the agent.
- Merging, resolving conflicts, and updating a branch from the default branch.
- Issues, and agents that lead other agents (Phase 4).
- Pull requests on other services than GitHub. Pushing works with any remote.
- Notifications after quitting, or on another device.

## Risks

| Risk | What we do |
|---|---|
| macOS refuses notifications without a certificate | Step 1 finds out before anything is built on it. The number on the Dock icon needs no permission |
| Something private gets pushed | The user sees every file, the title and the text before each step, and each step needs its own click |
| The user's hooks take long or ask something | A time limit, no terminal to ask in, and the hook's own message |
| `gh` changes its output | Only its documented `--json` fields are read |

## Done when

Every check passes on Mac, the user has taken real work from a prompt to a pull request with Sente, and the design doc records the results. Then stop. Phase 4 needs its own plan and the user's go-ahead.
