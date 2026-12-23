import type { SessionState } from "./daemon/api";
import { stateName } from "./sessions";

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

export function StateDot({ state }: { state: SessionState }) {
  return <span aria-hidden="true" className={`size-2.5 flex-none border-2 ${MARKS[state.type]}`} />;
}

export function StateMark({ state }: { state: SessionState }) {
  return (
    <span className="flex items-center gap-2">
      <StateDot state={state} />
      {stateName(state)}
    </span>
  );
}
