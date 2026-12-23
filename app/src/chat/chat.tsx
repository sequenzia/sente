import { useMemo } from "react";
import { Button } from "../button";
import type { Reply, Request, SessionInfo } from "../daemon/api";
import type { Chat as OpenChat } from "../daemon/connection";
import { cardKey } from "../requests/cards";
import { RequestCard } from "../requests/request-card";
import { useCards } from "../requests/use-cards";
import { agentName, modeName, place, repository, title } from "../sessions";
import { StateMark } from "../state-mark";
import { ChatLog } from "./chat-log";
import { Composer } from "./composer";
import { useScroll } from "./use-scroll";

interface Props {
  session: SessionInfo;
  chat: OpenChat;
  drafts: Map<string, string>;
  request(request: Request): Promise<Reply>;
}

/** One session's chat. Give it the session's ID as its key, because it keeps state about it. */
export function Chat({ session, chat, drafts, request }: Props) {
  const { items, isTurnRunning } = chat.log;
  const { cards, isHeld, area } = useCards(useMemo(() => [session], [session]));
  const { box, content, fixed, isAtEnd, toEnd, stay } = useScroll(isHeld);
  return (
    <main className="flex min-w-0 flex-1 flex-col">
      <Header session={session} />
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
              {cards.map((card) => (
                <RequestCard key={cardKey(card)} card={card} request={request} />
              ))}
            </div>
          </div>
        </div>
        {!isAtEnd && (
          <div className="absolute bottom-3 self-center rounded-lg shadow-lg">
            <Button onClick={toEnd}>Jump to the end</Button>
          </div>
        )}
      </div>
      <Composer session={session} isTurnRunning={isTurnRunning} drafts={drafts} request={request} />
    </main>
  );
}

function Header({ session }: { session: SessionInfo }) {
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
