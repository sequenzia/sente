import type { SessionInfo } from "./daemon/api";
import { agentName, modeName, place, repository, title } from "./sessions";
import { StateMark } from "./state-mark";

/** What an open session is about, above its chat or terminal. */
export function SessionHeader({ session }: { session: SessionInfo }) {
  const { agent, model, mode, state } = session;
  return (
    <div className="flex-none border-line border-b px-7 py-3.5">
      <h1 className="truncate font-semibold text-[17px] leading-snug">{title(session)}</h1>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-0.5 text-[13px] text-soft">
        <span role="status" className="text-ink">
          <StateMark state={state} />
        </span>
        <span>
          {repository(session)}, {place(session)}
        </span>
        <span>{model ? `${agentName(agent)}, ${model}` : agentName(agent)}</span>
        <span>{modeName(mode)}</span>
      </div>
    </div>
  );
}
