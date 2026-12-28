import { useEffect, useMemo, useState } from "react";
import type { Changes, Reply, Request, SessionInfo } from "../daemon/api";
import { isRunning } from "../sessions";
import { type Known, UNKNOWN, Watch } from "./watch";

/** How long to wait between two looks at the files of an agent that is at work, in milliseconds. */
const LOOK_AGAIN_AFTER = 3000;

interface Options {
  session: SessionInfo;
  isConnected: boolean;
  /** The user is looking at the changes. */
  isShown: boolean;
  request(request: Request): Promise<Reply>;
}

/** What a session has changed. Give the component that uses this the session's ID as its key. */
export function useChanges({ session, isConnected, isShown, request }: Options) {
  const [listed, setListed] = useState<Known<Changes>>(UNKNOWN);
  const { id, state, worktree } = session;
  const watch = useMemo(() => {
    const ask = async () => {
      const reply = await request({ type: "list_changes", data: { session: id } });
      if (reply.type !== "changes") {
        throw new Error("The daemon gave an answer to something else.");
      }
      return reply.data;
    };
    return new Watch(ask, isSameState, setListed);
  }, [id, request]);

  // The files have probably changed when a turn ends. Nothing tells us when someone else edits them.
  // biome-ignore lint/correctness/useExhaustiveDependencies: these are reasons to look again
  useEffect(() => {
    if (!isConnected) {
      return;
    }
    void watch.refresh();
    if (!isShown) {
      return;
    }
    const onFocus = () => void watch.refresh();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [watch, isConnected, isShown, state.type, worktree?.removed]);

  const isWatching = isConnected && isShown && isRunning(session);
  useEffect(() => {
    if (!isWatching) {
      return;
    }
    let timer = 0;
    const lookLater = () => {
      timer = window.setTimeout(async () => {
        await watch.refresh();
        if (timer) {
          lookLater();
        }
      }, LOOK_AGAIN_AFTER);
    };
    lookLater();
    return () => {
      clearTimeout(timer);
      timer = 0;
    };
  }, [watch, isWatching]);

  return { listed, watch };
}

/** The snapshot covers the files and the commits. */
export function isSameState(a: Changes, b: Changes): boolean {
  return (
    a.snapshot === b.snapshot &&
    a.branch === b.branch &&
    a.problems.join("\n") === b.problems.join("\n")
  );
}
