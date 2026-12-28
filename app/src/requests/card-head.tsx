import type { SessionInfo } from "../daemon/api";
import { agentName, place, repository, title } from "../sessions";
import { StateDot } from "../state-mark";

interface Props {
  /** The ID of the heading, which names the card. */
  id: string;
  session: SessionInfo;
  status: string;
  onOpen(session: string): void;
}

/** Which session a card in the overview is about. */
export function CardHead({ id, session, status, onOpen }: Props) {
  return (
    <div className="flex flex-col gap-0.5">
      <div className="flex items-center gap-2">
        <StateDot session={session} />
        <h2 id={id} className="flex min-w-0 font-semibold text-base">
          <button
            type="button"
            className="truncate underline-offset-3 hover:underline"
            onClick={() => onOpen(session.id)}
          >
            {title(session)}
          </button>
        </h2>
        <span className="ml-auto flex-none text-[13px] text-soft">{status}</span>
      </div>
      <p className="truncate pl-4.5 text-[13px] text-soft">
        {agentName(session.agent)} in {repository(session)}, {place(session)}
      </p>
    </div>
  );
}
