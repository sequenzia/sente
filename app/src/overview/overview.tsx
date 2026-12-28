import { Button } from "../button";
import type { Reply, Request, SessionInfo } from "../daemon/api";
import { cardKey } from "../requests/cards";
import { RequestCard } from "../requests/request-card";
import { TerminalCard } from "../requests/terminal-card";
import { useCards } from "../requests/use-cards";
import { inOrder } from "../sessions";
import { SessionTable } from "./session-table";

interface Props {
  sessions: readonly SessionInfo[];
  /** The sessions with a reply that the user has not seen. */
  unread: ReadonlySet<string>;
  onOpen(session: string): void;
  request(request: Request): Promise<Reply>;
  /** Left out unless the system blocks notifications. Opens its settings. */
  onAllow?(): void;
}

export function Overview({ sessions, unread, onOpen, request, onAllow }: Props) {
  const { cards, area } = useCards(sessions);
  const onCards = new Set(cards.map(({ session }) => session.id));
  const others = inOrder(sessions, unread).filter(({ id }) => !onCards.has(id));
  const waiting = sessions.filter(({ state }) => state.type === "needs_you").length;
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
          <div
            className="grid grid-cols-[repeat(auto-fit,minmax(min(420px,100%),1fr))] items-start gap-4"
            {...area}
          >
            {cards.map((card) =>
              card.request ? (
                <RequestCard
                  key={cardKey(card)}
                  session={card.session}
                  open={card.request}
                  isOpen={card.isOpen}
                  request={request}
                  onOpen={onOpen}
                />
              ) : (
                <TerminalCard key={cardKey(card)} card={card} onOpen={onOpen} />
              ),
            )}
          </div>
        )}
        {others.length > 0 && <SessionTable sessions={others} unread={unread} onOpen={onOpen} />}
        {onAllow && sessions.length > 0 && (
          <p className="flex flex-wrap gap-x-2 text-[13px] text-soft">
            Notifications are off, so Sente can't tell you when an agent needs you.
            <Button look="quiet" onClick={onAllow}>
              Open System Settings
            </Button>
          </p>
        )}
      </div>
    </main>
  );
}

function NoSessions() {
  return (
    <div className="flex flex-col gap-3">
      <h1 className="font-semibold text-[28px] leading-tight tracking-tight">No sessions yet</h1>
      <p className="text-soft">
        Start one with "New session" above, or from a terminal with{" "}
        <code className="text-ink">sente chat claude</code>.
      </p>
    </div>
  );
}
