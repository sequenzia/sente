import type { SessionInfo } from "../daemon/api";
import { age, agentName, detail, isRunning, place, repository, title } from "../sessions";
import { StateMark } from "../state-mark";
import { useNow } from "../use-now";

const HEAD = "border-line border-b px-3 py-2.5 font-medium text-[13px] text-soft";
const CELL = "border-line px-3 py-3 group-not-last:border-b";

export function SessionTable({ sessions }: { sessions: readonly SessionInfo[] }) {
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
          <Row key={session.id} session={session} now={now} />
        ))}
      </tbody>
    </table>
  );
}

function Row({ session, now }: { session: SessionInfo; now: number }) {
  const more = detail(session);
  const color = session.state.type === "failed" ? "text-problem" : "text-soft";
  return (
    <tr className="group">
      <th scope="row" className={`${CELL} pl-5 text-start font-normal`}>
        <div className="truncate font-semibold">{title(session)}</div>
        {more && (
          <div className={`truncate text-[13px] ${color}`} title={more}>
            {more}
          </div>
        )}
      </th>
      <td className={CELL}>
        <StateMark state={session.state} />
      </td>
      <td className={CELL}>
        <div className="truncate">{repository(session)}</div>
        <div className="truncate text-[13px] text-soft">{place(session)}</div>
      </td>
      <td className={CELL}>{agentName(session.agent)}</td>
      <td className={`${CELL} whitespace-nowrap pr-5 text-end text-soft`}>
        {isRunning(session) ? "now" : age(session.changed_at, now)}
      </td>
    </tr>
  );
}
