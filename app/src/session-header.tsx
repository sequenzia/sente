import type { ReactNode } from "react";
import type { SessionInfo } from "./daemon/api";
import { agentName, modeName, place, repository, title } from "./sessions";
import { StateMark } from "./state-mark";

interface Props {
  session: SessionInfo;
  /** Buttons at the end. */
  children?: ReactNode;
}

/** What an open session is about, above its chat or terminal. */
export function SessionHeader({ session, children }: Props) {
  const { agent, model, mode } = session;
  return (
    <div className="flex flex-none items-center gap-6 border-line border-b px-7 py-3.5">
      <div className="min-w-0 flex-1">
        <h1 className="truncate font-semibold text-[17px] leading-snug">{title(session)}</h1>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-0.5 text-[13px] text-soft">
          <span role="status" className="text-ink">
            <StateMark session={session} />
          </span>
          <span>
            {repository(session)}, {place(session)}
          </span>
          <span>{model ? `${agentName(agent)}, ${model}` : agentName(agent)}</span>
          <span>{modeName(mode)}</span>
        </div>
      </div>
      {children && <div className="flex-none">{children}</div>}
    </div>
  );
}
