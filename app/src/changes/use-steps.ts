import { useEffect, useMemo, useRef, useState } from "react";
import type { Changes, PullRequest, Remote, Reply, Request, SessionInfo } from "../daemon/api";
import { messageOf, RefusedError } from "../daemon/connection";
import {
  type CommitDraft,
  commitRequest,
  messageOfDraft,
  NEW_DRAFT,
  problemOf,
  type Server,
  type StepName,
  type Steps,
  stepsOf,
} from "./steps";
import { type Known, UNKNOWN, Watch } from "./watch";

/** The server's answer, or why there is none, for one state of the branch. */
interface Asked {
  branch: string;
  server: Server;
}

interface Options {
  session: SessionInfo;
  /** What the user sees. A commit has exactly this. */
  changes: Changes | null;
  /** Commits that are not finished yet, by session. They are kept while other sessions are open. */
  drafts: Map<string, CommitDraft>;
  isConnected: boolean;
  request(request: Request): Promise<Reply>;
  /** The changes after a commit. */
  onCommitted(changes: Changes): void;
  /** Something is no longer as the user saw it. */
  onOutdated(): void;
}

export interface Publishing {
  steps: Steps;
  server: Server;
  message: string;
  leftOut: ReadonlySet<string>;
  isBusy: boolean;
  /** Why the last step failed. */
  problem: string | null;
  /** The user has read the problem. */
  forgive(): void;
  write(message: string): void;
  toggle(path: string): void;
  commit(): void;
  push(): void;
  /** Asks the server again. */
  askAgain(): void;
  opened(repository: string, pullRequest: PullRequest): void;
}

/** Commits, pushes and pull requests of one session. */
export function useSteps(options: Options): Publishing | null {
  const { session, changes, drafts, isConnected, request, onCommitted, onOutdated } = options;
  const { id } = session;
  const [draft, setDraft] = useState(() => drafts.get(id) ?? NEW_DRAFT);
  const [busy, setBusy] = useState<StepName | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [committed, setCommitted] = useState<string | null>(null);
  const [isAskingAgain, setAskingAgain] = useState(false);

  // Asking the server can open a question, for example of the program that keeps the user's keys.
  // So nobody asks before there are commits, and then only when the user opens the changes or the
  // branch has new ones.
  const last = changes?.commits[0]?.id;
  const branch = last === undefined ? null : `${changes?.branch} ${last}`;
  const latest = useRef(branch);
  latest.current = branch;
  const [asked, setAsked] = useState<Known<Asked>>(UNKNOWN);
  const watch = useMemo(() => {
    const ask = async (): Promise<Asked> => {
      const branch = latest.current ?? "";
      try {
        const reply = await request({ type: "inspect_remote", data: { session: id } });
        if (reply.type !== "remote") {
          throw new Error("The daemon gave an answer to something else.");
        }
        return { branch, server: { type: "known", remote: reply.data } };
      } catch (error) {
        if (error instanceof RefusedError) {
          return { branch, server: { type: "failed", problem: error.message } };
        }
        throw error;
      }
    };
    return new Watch(ask, () => false, setAsked);
  }, [id, request]);
  useEffect(() => {
    if (isConnected && branch !== null) {
      void watch.refresh();
    }
  }, [watch, isConnected, branch]);

  if (!changes) {
    return null;
  }
  const server: Server =
    branch === null
      ? { type: "no_commits" }
      : asked.value?.branch === branch && !isAskingAgain
        ? asked.value.server
        : { type: "asking" };
  const steps = stepsOf({ session, changes, draft, server, isConnected, busy, committed });
  const message = messageOfDraft(draft, session, changes);

  function change(next: CommitDraft) {
    setDraft(next);
    drafts.set(id, next);
  }

  function tellRemote(remote: Remote) {
    watch.tell({ branch: branch ?? "", server: { type: "known", remote } });
  }

  async function run(step: StepName, wanted: Request): Promise<Reply | null> {
    setBusy(step);
    setProblem(null);
    try {
      return await request(wanted);
    } catch (error) {
      setProblem(messageOf(error));
      onOutdated();
      return null;
    } finally {
      setBusy(null);
    }
  }

  async function commit(changes: Changes) {
    const reply = await run("commit", commitRequest(session, changes, draft));
    if (reply?.type === "changes") {
      change({ message: "", leftOut: draft.leftOut });
      setCommitted(reply.data.commits[0]?.title ?? message);
      onCommitted(reply.data);
    }
  }

  async function push() {
    const reply = await run("push", { type: "push", data: { session: id } });
    if (reply?.type === "remote") {
      tellRemote(reply.data);
    }
  }

  return {
    steps,
    server,
    message,
    leftOut: draft.leftOut,
    isBusy: busy !== null,
    problem,
    forgive: () => setProblem(null),
    write: (message) => change({ ...draft, message }),
    toggle: (path) => {
      const leftOut = new Set(draft.leftOut);
      if (!leftOut.delete(path)) {
        leftOut.add(path);
      }
      change({ ...draft, leftOut });
    },
    commit: () => void commit(changes),
    push: () => void push(),
    askAgain: async () => {
      setAskingAgain(true);
      setProblem(null);
      await watch.refresh();
      setAskingAgain(false);
      // The step itself has little room for it.
      setProblem(problemOf(watch.known.value?.server));
    },
    opened: (repository, open) => {
      if (server.type === "known") {
        const pull_requests = { type: "available", data: { repository, open } } as const;
        tellRemote({ ...server.remote, pull_requests });
      } else {
        void watch.refresh();
      }
    },
  };
}
