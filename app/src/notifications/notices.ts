/** What the user hears about while looking at something else. */

import type { SessionInfo, SessionState } from "../daemon/api";
import { hasFinished, title } from "../sessions";

/**
 * Says which session it is about and what has happened, and nothing else: it can appear on a locked
 * screen, and commands and replies can be private.
 */
export interface Notice {
  session: string;
  title: string;
  text: string;
}

const TEXTS: Partial<Record<SessionState["type"], string>> = {
  needs_you: "Needs you",
  idle: "Finished",
  failed: "Failed",
  usage_limit: "Reached the usage limit",
  // By the user, but also by the agent itself, or because its terminal was lost.
  interrupted: "Interrupted",
};

/** What to say when a session's state has changed, if anything. */
export function noticeOf(before: SessionInfo, after: SessionInfo): Notice | null {
  const { type } = after.state;
  const text = TEXTS[type];
  if (!text || (type === "idle" && !hasFinished(before))) {
    return null;
  }
  return { session: after.id, title: title(after), text };
}
