import type { SessionInfo, SessionState } from "./daemon/api";
import { isStopped, stateName } from "./sessions";

const HOLLOW = "rounded-full border-soft";
const HALF = `${HOLLOW} bg-linear-to-r from-50% from-soft to-50% to-transparent`;
const RUNNING = "rounded-full border-working bg-working motion-safe:animate-pulse-ring";
const PROBLEM = "rounded-xs border-problem bg-problem";

/** Differs in shape as well as color. */
const MARKS: Record<SessionState["type"], string> = {
  needs_you: "rounded-full border-waiting bg-waiting",
  failed: PROBLEM,
  usage_limit: PROBLEM,
  interrupted: HALF,
  starting: RUNNING,
  working: RUNNING,
  idle: HOLLOW,
};

const STOPPED = "rounded-xs border-soft";

export function StateDot({ session }: { session: SessionInfo }) {
  const look = isStopped(session) ? STOPPED : MARKS[session.state.type];
  return <span aria-hidden="true" className={`size-2.5 flex-none border-2 ${look}`} />;
}

export function StateMark({ session }: { session: SessionInfo }) {
  return (
    <span className="flex items-center gap-2">
      <StateDot session={session} />
      {stateName(session)}
    </span>
  );
}
