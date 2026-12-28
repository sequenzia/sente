/** What can be done with a session's changes, and what each step says about that. */

import type { Changes, PullRequest, Remote, Request, SessionInfo } from "../daemon/api";
import { isInTurn } from "../sessions";
import { visible } from "./patch";

export type StepName = "commit" | "push" | "pull_request";

/** The branch on the server, as it is known for the commits that are shown. */
export type Server =
  /** The session has no commits, so nobody has asked. */
  | { type: "no_commits" }
  | { type: "asking" }
  | { type: "failed"; problem: string }
  | { type: "known"; remote: Remote };

/** What the user has chosen for the next commit. */
export interface CommitDraft {
  /** Missing until the user writes one. */
  message: string | null;
  /** All other files are part of it, also those that appear later. */
  leftOut: ReadonlySet<string>;
}

export const NEW_DRAFT: CommitDraft = { message: null, leftOut: new Set() };

export interface Step {
  label: string;
  about: string;
  isPossible: boolean;
}

interface Situation {
  session: SessionInfo;
  changes: Changes;
  draft: CommitDraft;
  server: Server;
  isConnected: boolean;
  busy: StepName | null;
  /** The title of the commit that the user has just made here. */
  committed: string | null;
}

export interface Steps {
  /** The one to do next, if any. */
  next: StepName | null;
  commit: Step;
  push: Step;
  pullRequest: Step & {
    /** The one that the branch already has. */
    open: PullRequest | null;
    /** The server could not say. */
    isUnknown: boolean;
  };
}

export function stepsOf(situation: Situation): Steps {
  const { busy, isConnected } = situation;
  const isFree = isConnected && busy === null;
  const only = <S extends Step>(step: S): S => ({
    ...step,
    isPossible: step.isPossible && isFree,
  });
  const commit = only(commitStep(situation));
  const push = only(pushStep(situation));
  const pullRequest = only(pullRequestStep(situation));
  const next = commit.isPossible
    ? "commit"
    : push.isPossible
      ? "push"
      : pullRequest.isPossible
        ? "pull_request"
        : null;
  return { next: busy ?? next, commit, push, pullRequest };
}

/** The session's title says what it is about, until there are commits that say it better. */
export function messageOfDraft(
  { message }: CommitDraft,
  { title }: SessionInfo,
  { commits }: Changes,
): string {
  return message ?? (commits.length === 0 ? (title ?? "") : "");
}

function chosenPaths({ leftOut }: CommitDraft, { uncommitted }: Changes): string[] {
  return uncommitted.map(({ path }) => path).filter((path) => !leftOut.has(path));
}

function commitStep({ session, changes, draft, busy, committed }: Situation): Step {
  const count = chosenPaths(draft, changes).length;
  const message = messageOfDraft(draft, session, changes);
  const label =
    busy === "commit" ? "Committing…" : count === 0 ? "Commit" : `Commit ${files(count)}`;
  const isNot = (about: string): Step => ({ label, about, isPossible: false });
  if (isInTurn(session)) {
    return isNot("You can commit when this turn ends.");
  }
  const isUnwritten = message.trim() === "";
  if (committed !== null && (changes.uncommitted.length === 0 || isUnwritten)) {
    return isNot(`Committed: ${visible(committed)}`);
  }
  if (changes.uncommitted.length === 0) {
    return isNot("There is nothing to commit.");
  }
  if (count === 0) {
    return isNot("Choose at least one file.");
  }
  if (isUnwritten) {
    return isNot("Write a message first.");
  }
  const where = changes.branch === null ? "Not on any branch" : `To ${visible(changes.branch)}`;
  return { label, about: `${where}, only on this computer.`, isPossible: true };
}

function pushStep({ server, busy }: Situation): Step {
  const label = busy === "push" ? "Pushing…" : "Push";
  const isNot = (about: string): Step => ({ label, about, isPossible: false });
  switch (server.type) {
    case "no_commits":
      return isNot("There is nothing to push yet.");
    case "asking":
      return isNot("Asking the server…");
    case "failed":
      return isNot(server.problem);
    case "known": {
      const { unpushed, refusal } = server.remote;
      const branch = visible(server.remote.branch);
      const address = shortAddress(server.remote.address);
      if (refusal !== null) {
        return isNot(visible(refusal));
      }
      if (unpushed.type === "nothing" || unpushed.type === "diverged") {
        return isNot(`${branch} is up to date on ${address}`);
      }
      const { commits } = unpushed.data;
      const what = commits === 1 ? "1 commit" : `${commits.toLocaleString()} commits`;
      return { label, about: `${what} from ${branch} to ${address}`, isPossible: true };
    }
  }
}

function pullRequestStep({ server, busy }: Situation): Steps["pullRequest"] {
  const label = busy === "pull_request" ? "Opening…" : "Pull request…";
  const isNot = (about: string) => ({
    label,
    about,
    isPossible: false,
    open: null,
    isUnknown: false,
  });
  if (server.type !== "known") {
    return isNot("Push first, then open a pull request.");
  }
  const { branch, default_branch, unpushed, refusal, pull_requests } = server.remote;
  if (pull_requests.type === "unavailable") {
    return { ...isNot(visible(pull_requests.data.reason)), isUnknown: true };
  }
  const { open, repository } = pull_requests.data;
  if (open) {
    const kind = open.draft ? "Draft pull request" : "Pull request";
    return { ...isNot(`${kind} ${open.number}: ${visible(open.title)}`), open };
  }
  if (branch === default_branch) {
    return isNot("A pull request needs a branch of its own.");
  }
  if (refusal !== null || unpushed.type !== "nothing" || default_branch === null) {
    return isNot("Push first, then open a pull request.");
  }
  const about = `Into ${visible(default_branch)} of ${visible(repository)}`;
  return { ...isNot(about), isPossible: true };
}

/** Commits exactly what the user sees. The daemon refuses if one of the files has changed since. */
export function commitRequest(session: SessionInfo, changes: Changes, draft: CommitDraft): Request {
  const data = {
    session: session.id,
    snapshot: changes.snapshot,
    message: messageOfDraft(draft, session, changes).trim(),
    paths: chosenPaths(draft, changes),
  };
  return { type: "commit", data };
}

/** Why the server could not answer everything, if so. */
export function problemOf(server: Server | undefined): string | null {
  if (server?.type === "failed") {
    return server.problem;
  }
  const pullRequests = server?.type === "known" ? server.remote.pull_requests : null;
  return pullRequests?.type === "unavailable" ? pullRequests.data.reason : null;
}

/** Where a pull request goes. */
export interface Destination {
  branch: string;
  into: string;
  /** The owner and the name. */
  repository: string;
}

export function destinationOf(server: Server): Destination | null {
  if (server.type !== "known" || server.remote.pull_requests.type !== "available") {
    return null;
  }
  const { branch, default_branch: into, pull_requests } = server.remote;
  return into === null ? null : { branch, into, repository: pull_requests.data.repository };
}

/** The title and text that a pull request starts with. */
export function newPullRequest(
  { title }: SessionInfo,
  { commits }: Changes,
): { title: string; body: string } {
  const [only, ...others] = commits;
  if (only && others.length === 0) {
    return { title: only.title, body: "" };
  }
  const lines = commits.map(({ title }) => `- ${title}`).reverse();
  return { title: title ?? "", body: lines.join("\n") };
}

export function files(count: number): string {
  return count === 1 ? "1 file" : `${count.toLocaleString()} files`;
}

/** Without what every web address of a repository has. */
function shortAddress(address: string): string {
  return visible(address.replace(/^https:\/\//, "").replace(/\.git$/, ""));
}
