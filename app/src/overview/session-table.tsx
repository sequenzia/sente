import type { SessionInfo } from "../daemon/api";
import { age, agentName, detail, isRunning, place, repository, title } from "../sessions";
import { StateMark } from "../state-mark";
import { useNow } from "../use-now";

const HEAD = "border-line border-b px-3 py-2.5 font-medium text-[13px] text-soft";
const CELL = "border-line px-3 py-3 group-not-last:border-b";

interface Props {
  sessions: readonly SessionInfo[];
  unread: ReadonlySet<string>;
  onOpen(session: string): void;
}

export function SessionTable({ sessions, unread, onOpen }: Props) {
  const now = useNow();
  return (
    <table className="w-full table-fixed border-separate border-spacing-0 overflow-clip rounded-xl border border-line bg-card">
      <thead>
        <tr>
          <th scope="col" className={`${HEAD} w-[44%] pl-5 text-start`}>
            Session
          </th>
          <th scope="col" className={`${HEAD} w-[15%] text-start`}>
            State
          </th>
          <th scope="col" className={`${HEAD} w-[21%] text-start`}>
            Repository
          </th>
          <th scope="col" className={`${HEAD} w-[10%] text-start`}>
            Agent
          </th>
          <th scope="col" className={`${HEAD} w-[10%] pr-5 text-end`}>
            Changed
          </th>
        </tr>
      </thead>
      <tbody>
        {sessions.map((session) => (
          <Row
            key={session.id}
            session={session}
            isUnread={unread.has(session.id)}
            now={now}
            onOpen={onOpen}
          />
        ))}
      </tbody>
    </table>
  );
}

interface RowProps {
  session: SessionInfo;
  isUnread: boolean;
  now: number;
  onOpen(session: string): void;
}

function Row({ session, isUnread, now, onOpen }: RowProps) {
  const more = isUnread ? "New reply" : detail(session);
  const color = isUnread
    ? "text-working"
    : session.state.type === "failed"
      ? "text-problem"
      : "text-soft";
  return (
    <tr className="group relative hover:bg-raised">
      <th scope="row" className={`${CELL} pl-5 text-start font-normal`}>
        <button
          type="button"
          // The whole row can be clicked.
          className="block max-w-full truncate font-semibold after:absolute after:inset-0"
          title={more ?? undefined}
          onClick={() => onOpen(session.id)}
        >
          {title(session)}
        </button>
        {more && <div className={`truncate text-[13px] ${color}`}>{more}</div>}
      </th>
      <td className={CELL}>
        <StateMark session={session} />
      </td>
      <td className={CELL}>
        <div className="truncate">{repository(session)}</div>
        <div className="truncate text-[13px] text-soft">{place(session)}</div>
      </td>
      <td className={CELL}>
        <div>{agentName(session.agent)}</div>
        {session.interface === "terminal" && (
          <div className="text-[13px] text-soft">In a terminal</div>
        )}
      </td>
      <td className={`${CELL} whitespace-nowrap pr-5 text-end text-soft`}>
        {isRunning(session) ? "now" : age(session.changed_at, now)}
      </td>
    </tr>
  );
}
