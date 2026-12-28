import { useEffect, useMemo } from "react";
import { Button } from "../button";
import type { Reply, Request, SessionInfo } from "../daemon/api";
import type { Chat as OpenChat } from "../daemon/connection";
import { cardKey } from "../requests/cards";
import { RequestCard } from "../requests/request-card";
import { useCards } from "../requests/use-cards";
import { ChatLog } from "./chat-log";
import { Composer } from "./composer";
import { useScroll } from "./use-scroll";

interface Props {
  session: SessionInfo;
  chat: OpenChat;
  drafts: Map<string, string>;
  request(request: Request): Promise<Reply>;
}

/** One session's chat. After it has moved to the terminal, it can only be read. */
export function Chat({ session, chat, drafts, request }: Props) {
  const { items, isTurnRunning } = chat.log;
  const { cards, isHeld, area } = useCards(useMemo(() => [session], [session]));
  const { box, content, fixed, isAtEnd, toEnd, stay } = useScroll(isHeld);
  const hasMoved = session.interface === "terminal";

  useEffect(() => {
    if (hasMoved) {
      // Lets the keyboard scroll. Otherwise the message box has the focus.
      box.current?.focus();
    }
  }, [hasMoved, box]);

  return (
    <>
      <div className="relative flex min-h-0 flex-1 flex-col">
        <div
          ref={box}
          role="log"
          aria-label="Messages"
          aria-busy={isTurnRunning}
          // biome-ignore lint/a11y/noNoninteractiveTabindex: lets the keyboard scroll it
          tabIndex={0}
          className="flex min-h-0 flex-1 flex-col-reverse overflow-y-auto [overflow-anchor:none] focus-visible:-outline-offset-2"
        >
          <div
            ref={content}
            className="mx-auto mb-auto flex w-full max-w-[816px] flex-col gap-4.5 p-7 text-[15px] leading-[1.6]"
          >
            {chat.problem && (
              <p role="alert" className="text-problem">
                {chat.problem}
              </p>
            )}
            <ChatLog
              items={items}
              folder={session.folder.path}
              isWaiting={session.waiting.length > 0}
              onRead={stay}
            />
            <div
              ref={fixed}
              className="flex flex-col gap-4 text-sm leading-normal empty:-mt-4.5"
              {...area}
            >
              {cards.map(
                (card) =>
                  card.request && (
                    <RequestCard
                      key={cardKey(card)}
                      session={card.session}
                      open={card.request}
                      isOpen={card.isOpen}
                      request={request}
                    />
                  ),
              )}
            </div>
          </div>
        </div>
        {!isAtEnd && (
          <div className="absolute bottom-3 self-center rounded-lg shadow-lg">
            <Button onClick={toEnd}>Jump to the end</Button>
          </div>
        )}
      </div>
      {!hasMoved && (
        <Composer
          session={session}
          isTurnRunning={isTurnRunning}
          drafts={drafts}
          request={request}
        />
      )}
    </>
  );
}
