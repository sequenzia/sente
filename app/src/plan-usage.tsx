import type { AgentUsage } from "./daemon/api";
import { agentName, resetTime } from "./sessions";
import { useNow } from "./use-now";

/** How much of each plan is used. Leaves out numbers from before a window's last reset. */
export function PlanUsage({ usage }: { usage: readonly AgentUsage[] }) {
  const now = useNow();
  const windows = [...usage]
    .sort((a, b) => a.agent.localeCompare(b.agent))
    .flatMap(({ agent, usage }) => usage.windows.map((window) => ({ agent, ...window })))
    .filter(({ resets_at }) => resets_at === null || resets_at * 1000 > now);
  if (windows.length === 0) {
    return null;
  }
  return (
    <div className="ml-auto flex flex-wrap items-center gap-x-5 gap-y-1 text-[13px] text-soft">
      <span>Plan used</span>
      {windows.map(({ agent, name, used_percent, resets_at }) => {
        const percent = Math.min(100, Math.round(used_percent));
        const isFull = percent >= 100;
        return (
          <span
            key={`${agent} ${name}`}
            title={resets_at === null ? undefined : `Resets ${resetTime(resets_at, now)}`}
            className="flex items-center gap-2"
          >
            <span>
              <strong className="font-semibold text-ink">{agentName(agent)}</strong> {name}
            </span>
            <span
              aria-hidden="true"
              className="h-[5px] w-12 overflow-hidden max-lg:hidden rounded-full bg-raised"
            >
              <span
                className={`block h-full ${isFull ? "bg-problem" : "bg-soft"}`}
                style={{ width: `${percent}%` }}
              />
            </span>
            <span className={`tabular-nums ${isFull ? "text-problem" : ""}`}>{percent}%</span>
          </span>
        );
      })}
    </div>
  );
}
