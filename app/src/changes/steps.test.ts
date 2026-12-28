import { expect, test } from "vitest";
import type { Changes, Commit, PullRequest, Remote, SessionInfo } from "../daemon/api";
import { changedFile, changes, remote, session } from "../testing";
import {
  type CommitDraft,
  commitRequest,
  destinationOf,
  NEW_DRAFT,
  newPullRequest,
  problemOf,
  type Server,
  stepsOf,
} from "./steps";

const FILES = [changedFile("a.ts"), changedFile("b.ts")];
const commit = (title: string): Commit => ({ id: title, title, at: 0 });

interface Fields {
  session?: Partial<SessionInfo>;
  changes?: Partial<Changes>;
  draft?: Partial<CommitDraft>;
  server?: Server;
  isConnected?: boolean;
  busy?: "commit" | "push" | "pull_request";
  committed?: string;
}

const steps = (fields: Fields) =>
  stepsOf({
    session: session(fields.session),
    changes: changes(fields.changes),
    draft: { ...NEW_DRAFT, ...fields.draft },
    server: fields.server ?? { type: "no_commits" },
    isConnected: fields.isConnected ?? true,
    busy: fields.busy ?? null,
    committed: fields.committed ?? null,
  });

const known = (fields: Partial<Remote>): Server => ({ type: "known", remote: remote(fields) });
const available = (open: PullRequest | null): Remote["pull_requests"] => ({
  type: "available",
  data: { repository: "me/ferry", open },
});

test("a commit has all files that are not left out", () => {
  const all = steps({ changes: { uncommitted: FILES } });
  expect(all.commit).toEqual({
    label: "Commit 2 files",
    about: "To sente/a, only on this computer.",
    isPossible: true,
  });
  expect(all.next).toBe("commit");
  const one = steps({ changes: { uncommitted: FILES }, draft: { leftOut: new Set(["a.ts"]) } });
  expect(one.commit.label).toBe("Commit 1 file");
  const none = { leftOut: new Set(["a.ts", "b.ts", "gone.ts"]) };
  const { commit } = steps({ changes: { uncommitted: FILES }, draft: none });
  expect(commit).toEqual({
    label: "Commit",
    about: "Choose at least one file.",
    isPossible: false,
  });
});

test("nobody can commit while the agent is in the middle of something", () => {
  for (const type of ["starting", "working", "needs_you"] as const) {
    const { commit, next } = steps({
      session: { state: { type } },
      changes: { uncommitted: FILES },
    });
    expect(commit.isPossible).toBe(false);
    expect(commit.about).toBe("You can commit when this turn ends.");
    expect(next).toBeNull();
  }
});

test("the message is the session's title at first, and never empty", () => {
  const uncommitted = FILES;
  const later = { uncommitted, commits: [commit("One")] };
  expect(steps({ changes: later }).commit.about).toBe("Write a message first.");
  expect(steps({ changes: later, draft: { message: "Two" } }).commit.isPossible).toBe(true);
  expect(steps({ changes: { uncommitted }, draft: { message: " \n" } }).commit.isPossible).toBe(
    false,
  );
  expect(steps({ changes: { uncommitted }, session: { title: null } }).commit.isPossible).toBe(
    false,
  );
});

test("what was just committed is said until there is something else to say", () => {
  expect(steps({}).commit.about).toBe("There is nothing to commit.");
  expect(steps({ committed: "One" }).commit.about).toBe("Committed: One");
  const more = { uncommitted: FILES, commits: [commit("One")] };
  expect(steps({ committed: "One", changes: more }).commit.about).toBe("Committed: One");
  const leftOut = new Set(["a.ts", "b.ts"]);
  expect(steps({ committed: "One", changes: more, draft: { leftOut } }).commit.about).toBe(
    "Committed: One",
  );
  const next = steps({ committed: "One", changes: more, draft: { message: "Two" } });
  expect(next.commit.about).toContain("To sente/a");
  expect(steps({ changes: { uncommitted: FILES, branch: null } }).commit.about).toBe(
    "Not on any branch, only on this computer.",
  );
});

test("a push says what goes where", () => {
  const one = steps({ server: known({ unpushed: { type: "commits", data: { commits: 1 } } }) });
  expect(one.push.about).toBe("1 commit from sente/a to example.com/me/ferry");
  expect(one.push.isPossible).toBe(true);
  expect(one.next).toBe("push");
  const unpushed = { type: "new_branch", data: { commits: 3 } } as const;
  const address = "git@example.com:me/ferry.git";
  expect(steps({ server: known({ unpushed, address }) }).push.about).toBe(
    "3 commits from sente/a to git@example.com:me/ferry",
  );
});

test("a push that is not possible says why", () => {
  const about = (server: Server) => {
    const { push } = steps({ server });
    expect(push.isPossible).toBe(false);
    return push.about;
  };
  expect(about({ type: "no_commits" })).toBe("There is nothing to push yet.");
  expect(about({ type: "asking" })).toBe("Asking the server…");
  expect(about({ type: "failed", problem: "no network" })).toBe("no network");
  expect(about(known({}))).toBe("sente/a is up to date on example.com/me/ferry");
  const unpushed = { type: "commits", data: { commits: 2 } } as const;
  expect(about(known({ unpushed, refusal: "main is the default branch" }))).toBe(
    "main is the default branch",
  );
});

test("a pull request comes after the push", () => {
  const ready = steps({ server: known({ pull_requests: available(null) }) });
  expect(ready.pullRequest.about).toBe("Into main of me/ferry");
  expect(ready.pullRequest.isPossible).toBe(true);
  expect(ready.next).toBe("pull_request");
  const unpushed = { type: "commits", data: { commits: 1 } } as const;
  const early = [
    known({ pull_requests: available(null), unpushed }),
    known({ pull_requests: available(null), refusal: "diverged" }),
    known({ pull_requests: available(null), default_branch: null }),
    { type: "no_commits" } as const,
    { type: "asking" } as const,
  ];
  for (const server of early) {
    const { pullRequest } = steps({ server });
    expect(pullRequest.isPossible).toBe(false);
    expect(pullRequest.about).toBe("Push first, then open a pull request.");
  }
  const main = known({ pull_requests: available(null), branch: "main", refusal: "no" });
  expect(steps({ server: main }).pullRequest.about).toBe(
    "A pull request needs a branch of its own.",
  );
});

test("a branch has only one pull request", () => {
  const open = { number: 7, url: "https://example.com/7", title: "Add a poem", draft: false };
  const { pullRequest, next } = steps({ server: known({ pull_requests: available(open) }) });
  expect(pullRequest.about).toBe("Pull request 7: Add a poem");
  expect(pullRequest.open).toBe(open);
  expect(pullRequest.isPossible).toBe(false);
  expect(next).toBeNull();
  const draft = known({ pull_requests: available({ ...open, draft: true }) });
  expect(steps({ server: draft }).pullRequest.about).toBe("Draft pull request 7: Add a poem");
  const hidden = known({ pull_requests: available({ ...open, title: "Add\u202e a poem" }) });
  expect(steps({ server: hidden }).pullRequest.about).toBe("Pull request 7: Add\\u{202e} a poem");
  const none = known({ pull_requests: { type: "unavailable", data: { reason: "Install gh" } } });
  expect(steps({ server: none }).pullRequest).toMatchObject({
    about: "Install gh",
    isUnknown: true,
    isPossible: false,
  });
});

test("one step at a time, and none without a connection", () => {
  const unpushed = { type: "commits", data: { commits: 1 } } as const;
  const both = { changes: { uncommitted: FILES }, server: known({ unpushed }) };
  const offline = steps({ ...both, isConnected: false });
  expect([offline.commit.isPossible, offline.push.isPossible]).toEqual([false, false]);
  const busy = steps({ ...both, busy: "push" });
  expect([busy.commit.isPossible, busy.push.isPossible]).toEqual([false, false]);
  expect(busy.push.label).toBe("Pushing…");
  // Its button stays the one that stands out.
  expect(busy.next).toBe("push");
  expect(steps({ ...both, busy: "commit" }).commit.label).toBe("Committing…");
});

test("a pull request starts with its only commit, or with a list of all", () => {
  const info = session({ title: "Write poems" });
  expect(newPullRequest(info, changes({ commits: [commit("Add a poem")] }))).toEqual({
    title: "Add a poem",
    body: "",
  });
  const commits = [commit("Second"), commit("First")];
  expect(newPullRequest(info, changes({ commits }))).toEqual({
    title: "Write poems",
    body: "- First\n- Second",
  });
});

test("a commit names the state and the files that the user sees", () => {
  const shown = changes({ snapshot: "s", uncommitted: FILES });
  const leftOut = new Set(["b.ts"]);
  expect(commitRequest(session(), shown, { message: " Two\n\nMore\n", leftOut })).toEqual({
    type: "commit",
    data: { session: "a", snapshot: "s", message: "Two\n\nMore", paths: ["a.ts"] },
  });
  expect(commitRequest(session(), shown, NEW_DRAFT)).toMatchObject({
    data: { message: "Fix the timetable", paths: ["a.ts", "b.ts"] },
  });
});

test("a problem of the server can be shown in full", () => {
  expect(problemOf(undefined)).toBeNull();
  expect(problemOf({ type: "failed", problem: "no network" })).toBe("no network");
  expect(problemOf(known({}))).toBeNull();
  const none = known({ pull_requests: { type: "unavailable", data: { reason: "Install gh" } } });
  expect(problemOf(none)).toBe("Install gh");
});

test("a pull request goes where the server says", () => {
  expect(destinationOf(known({}))).toEqual({
    branch: "sente/a",
    into: "main",
    repository: "me/ferry",
  });
  expect(destinationOf({ type: "asking" })).toBeNull();
  expect(destinationOf(known({ default_branch: null }))).toBeNull();
});
