import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { Button } from "./button";
import { Chat } from "./chat/chat";
import { SessionList } from "./chat/session-list";
import type { Request } from "./daemon/api";
import type { Daemon, Status } from "./daemon/connection";
import { NewSession } from "./new-session/new-session";
import { Overview } from "./overview/overview";
import { PlanUsage } from "./plan-usage";
import { Quit } from "./quit/quit";
import type { Quitting } from "./quit/quitting";
import type { Terminals } from "./terminal/link";
import { nextScreen, TerminalView } from "./terminal/terminal-view";

interface Props {
  daemon: Daemon;
  shell: Quitting & Terminals;
}

export function App({ daemon, shell }: Props) {
  const { status, sessions, usage, models, chat, unread } = useSyncExternalStore(
    daemon.subscribe,
    daemon.snapshot,
  );
  const [drafts] = useState(() => new Map<string, string>());
  const [isNew, setNew] = useState(false);
  const request = useCallback((request: Request) => daemon.request(request), [daemon]);
  // Whether the chat from before is shown instead of the terminal.
  const [isReading, setReading] = useState(false);
  const onOpen = useCallback(
    (session: string | null) => {
      setReading(false);
      daemon.open(session);
    },
    [daemon],
  );
  const area = useRef<HTMLDivElement>(null);
  const screen = () => nextScreen(area.current ?? document.body);
  const isEmpty = sessions.length === 0;
  const open = chat && sessions.find(({ id }) => id === chat.session);
  const hasChat = chat?.log.items.some(({ type }) => type !== "note");

  // In a terminal, every key without Command goes to the agent, also Tab.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.metaKey && event.key === "[" && !document.querySelector("dialog[open]")) {
        event.preventDefault();
        onOpen(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onOpen]);

  return (
    <div className="flex h-screen flex-col">
      <header className="flex flex-none flex-wrap items-center gap-x-6 gap-y-3 border-line border-b px-6 py-3">
        <Wordmark onClick={() => onOpen(null)} />
        <div className="ml-auto flex items-center gap-6">
          <PlanUsage usage={usage} />
          <Button isOff={status.type !== "connected"} onClick={() => setNew(true)}>
            New session
          </Button>
        </div>
      </header>
      {status.type !== "connected" && (
        <Connection status={status} onRetry={() => daemon.connect()} />
      )}
      {(status.type === "connected" || !isEmpty) && (
        // Dimmed while it can be out of date.
        <div
          ref={area}
          className={`flex min-h-0 flex-1 ${status.type === "failed" ? "opacity-50" : ""}`}
        >
          {open ? (
            <>
              <SessionList sessions={sessions} unread={unread} current={open.id} onOpen={onOpen} />
              {open.interface === "terminal" && !isReading ? (
                <TerminalView
                  key={open.id}
                  session={open}
                  terminals={shell}
                  isConnected={status.type === "connected"}
                  request={request}
                  onChat={hasChat ? () => setReading(true) : undefined}
                />
              ) : (
                <Chat
                  key={open.id}
                  session={open}
                  chat={chat}
                  drafts={drafts}
                  screen={screen}
                  request={request}
                  onTerminal={() => setReading(false)}
                />
              )}
            </>
          ) : (
            <Overview sessions={sessions} unread={unread} onOpen={onOpen} request={request} />
          )}
        </div>
      )}
      {isNew && (
        <NewSession
          sessions={sessions}
          models={models}
          open={open || undefined}
          screen={screen}
          request={request}
          onStarted={onOpen}
          onClose={() => setNew(false)}
        />
      )}
      <Quit daemon={daemon} shell={shell} sessions={sessions} />
    </div>
  );
}

function Wordmark({ onClick }: { onClick(): void }) {
  return (
    <button
      type="button"
      aria-label="Sente, all sessions"
      className="flex items-center gap-2 font-semibold text-base"
      onClick={onClick}
    >
      <svg width="26" height="16" viewBox="0 0 26 16" aria-hidden="true">
        <circle cx="17.5" cy="8" r="6.75" fill="none" stroke="currentColor" strokeWidth="1.5" />
        <circle cx="8" cy="8" r="7.5" fill="currentColor" />
      </svg>
      Sente
    </button>
  );
}

function Connection({ status, onRetry }: { status: Status; onRetry(): void }) {
  if (status.type !== "failed") {
    return (
      <p role="status" className="flex-none px-6 py-3 text-soft">
        Connecting…
      </p>
    );
  }
  return (
    <div
      role="alert"
      className="flex flex-none items-center gap-4 border-line border-b bg-card px-6 py-3"
    >
      <p className="min-w-0 flex-1 wrap-anywhere">
        <span className="font-semibold text-problem">Sente isn't connected. </span>
        {status.message}
      </p>
      <Button onClick={onRetry}>Try again</Button>
    </div>
  );
}
