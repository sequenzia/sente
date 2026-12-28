import { useLayoutEffect, useState } from "react";
import type { SessionInfo } from "../daemon/api";
import { inOrder, repository, stateName, title } from "../sessions";
import { StateDot } from "../state-mark";

interface Props {
  sessions: readonly SessionInfo[];
  unread: ReadonlySet<string>;
  /** The session that is open. */
  current: string;
  onOpen(session: string | null): void;
}

/** Keeps its order while the pointer is on it, so that no other session moves under a click. */
export function SessionList({ sessions, unread, current, onOpen }: Props) {
  const [isPointed, setPointed] = useState(false);
  const [order, setOrder] = useState(() => ids(sessions, unread));
  useLayoutEffect(() => {
    if (!isPointed) {
      setOrder(ids(sessions, unread));
    }
  }, [sessions, unread, isPointed]);

  const shown = [...sessions]
    .filter(({ id }) => order.includes(id))
    .sort((a, b) => order.indexOf(a.id) - order.indexOf(b.id));
  return (
    <nav
      aria-label="Sessions"
      className="flex w-[272px] flex-none flex-col gap-0.5 overflow-y-auto border-line border-r p-3 max-[860px]:hidden"
      onPointerEnter={() => setPointed(true)}
      onPointerLeave={() => setPointed(false)}
    >
      <button
        type="button"
        aria-keyshortcuts="Meta+["
        className="mb-1.5 flex min-h-9 flex-none items-center gap-2 rounded-lg px-2.5 text-soft hover:bg-raised"
        onClick={() => onOpen(null)}
      >
        <BackArrow />
        All sessions
        <kbd className="ml-auto font-sans text-[13px]">⌘[</kbd>
      </button>
      {shown.map((session) => {
        const isCurrent = session.id === current;
        const isUnread = unread.has(session.id);
        return (
          <button
            key={session.id}
            type="button"
            aria-current={isCurrent || undefined}
            className={`flex flex-none items-start gap-2 rounded-lg px-2.5 py-2 text-start hover:bg-raised ${isCurrent ? "bg-raised" : ""}`}
            onClick={() => onOpen(session.id)}
          >
            <span className="flex pt-[5px]">
              <StateDot session={session} />
            </span>
            <span className="min-w-0 flex-1">
              <span className={`block truncate ${isCurrent || isUnread ? "font-semibold" : ""}`}>
                {title(session)}
              </span>
              <span className="block truncate text-[13px] text-soft">
                {repository(session)},{" "}
                {isUnread ? (
                  <span className="text-working">new reply</span>
                ) : (
                  stateName(session).toLowerCase()
                )}
              </span>
            </span>
          </button>
        );
      })}
    </nav>
  );
}

function ids(sessions: readonly SessionInfo[], unread: ReadonlySet<string>): string[] {
  return inOrder(sessions, unread).map(({ id }) => id);
}

function BackArrow() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
      <path
        d="M7.5 2 3.5 6l4 4"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.6"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}
