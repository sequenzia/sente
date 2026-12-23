import { type FocusEvent, useLayoutEffect, useState } from "react";
import type { Reply, Request, SessionInfo } from "../daemon/api";
import { inOrder } from "../sessions";
import { arrange, cardKey } from "./cards";
import { RequestCard } from "./request-card";
import { SessionTable } from "./session-table";

interface Props {
  sessions: readonly SessionInfo[];
  request(request: Request): Promise<Reply>;
}

export function Overview({ sessions, request }: Props) {
  const [isPointed, setPointed] = useState(false);
  const [isFocused, setFocused] = useState(false);
  const hold = isPointed || isFocused;
  const [cards, setCards] = useState(() => arrange([], sessions, false));
  useLayoutEffect(() => setCards((cards) => arrange(cards, sessions, hold)), [sessions, hold]);

  const onCards = new Set(cards.map(({ session }) => session.id));
  const others = inOrder(sessions).filter(({ id }) => !onCards.has(id));
  const waiting = sessions.filter((session) => session.waiting.length > 0).length;
  return (
    <main className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto flex max-w-[1120px] flex-col gap-8 px-6 pt-9 pb-12">
        {sessions.length === 0 ? (
          <NoSessions />
        ) : (
          <div role="status">
            <h1 className="font-semibold text-[28px] leading-tight tracking-tight">
              {waiting === 0
                ? "Nothing needs you right now"
                : waiting === 1
                  ? "1 session needs you"
                  : `${waiting} sessions need you`}
            </h1>
          </div>
        )}
        {cards.length > 0 && (
          // biome-ignore lint/a11y/noStaticElementInteractions: only notices when the user is about to answer
          <div
            className="grid grid-cols-[repeat(auto-fit,minmax(min(420px,100%),1fr))] items-start gap-4"
            onPointerEnter={() => setPointed(true)}
            onPointerLeave={() => setPointed(false)}
            onFocus={(event) => setFocused(event.target.matches(":focus-visible"))}
            onBlur={(event) => setFocused(isInside(event))}
          >
            {cards.map((card) => (
              <RequestCard key={cardKey(card)} card={card} request={request} />
            ))}
          </div>
        )}
        {others.length > 0 && <SessionTable sessions={others} />}
      </div>
    </main>
  );
}

/** Whether the focus only moves to another place in the same element. */
function isInside(event: FocusEvent): boolean {
  return event.currentTarget.contains(event.relatedTarget) && event.relatedTarget !== null;
}

function NoSessions() {
  return (
    <div className="flex flex-col gap-3">
      <h1 className="font-semibold text-[28px] leading-tight tracking-tight">No sessions yet</h1>
      <p className="text-soft">
        Start one from a terminal, inside a repository, with{" "}
        <code className="text-ink">sente chat claude</code> or{" "}
        <code className="text-ink">sente chat codex</code>.
      </p>
    </div>
  );
}
