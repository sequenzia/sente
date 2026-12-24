import { useEffect, useRef, useState } from "react";
import "@xterm/xterm/css/xterm.css";
import { Button } from "../button";
import type { Reply, Request, Screen, SessionInfo } from "../daemon/api";
import { messageOf } from "../daemon/connection";
import { SessionHeader } from "../session-header";
import { agentName, detail } from "../sessions";
import type { Terminals } from "./link";
import { screenOf, TerminalScreen } from "./screen";

/** What surrounds a terminal, in pixels. Only for the estimate below. */
const SESSION_LIST = 272;
const LIST_IS_HIDDEN_UP_TO = 860;
const BESIDE = 12;
const ABOVE_AND_BELOW = 87;

interface Props {
  session: SessionInfo;
  terminals: Terminals;
  isConnected: boolean;
  request(request: Request): Promise<Reply>;
  /** Shows the chat from before the session moved here. Left out if there was none. */
  onChat?(): void;
}

/** The screen of a terminal that opens next, given the element that shows the sessions. */
export function nextScreen(area: Element): Screen {
  const { width, height } = area.getBoundingClientRect();
  const list = width > LIST_IS_HIDDEN_UP_TO ? SESSION_LIST : 0;
  return screenOf(width - list - BESIDE, height - ABOVE_AND_BELOW);
}

/** One session's terminal. Give it the session's ID as its key, because it keeps state about it. */
export function TerminalView({ session, terminals, isConnected, request, onChat }: Props) {
  const { id, agent, state } = session;
  const box = useRef<HTMLDivElement>(null);
  const [screen, setScreen] = useState<TerminalScreen | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [isAsking, setAsking] = useState(false);
  const isRunning = session.agent_running || state.type === "starting";

  useEffect(() => {
    if (!box.current) {
      return;
    }
    const screen = new TerminalScreen(box.current);
    screen.focus();
    setScreen(screen);
    return () => screen.dispose();
  }, []);

  // Also after the daemon was replaced, and if someone else has started the agent again.
  useEffect(() => {
    if (screen && isConnected && isRunning) {
      setProblem(null);
      screen.show(terminals, id, setProblem);
    }
  }, [screen, terminals, id, isConnected, isRunning]);

  const startAgain = async () => {
    if (!screen) {
      return;
    }
    setAsking(true);
    setProblem(null);
    try {
      await request({ type: "start_terminal", data: { session: id, screen: screen.screen() } });
      screen.focus();
    } catch (error) {
      setProblem(messageOf(error));
    }
    setAsking(false);
  };

  return (
    <main className="flex min-w-0 flex-1 flex-col">
      <SessionHeader session={session}>
        {onChat && <Button onClick={onChat}>Read the chat</Button>}
      </SessionHeader>
      <section aria-label="Terminal" className="flex min-h-0 flex-1 py-2 pl-3">
        <div ref={box} className="min-w-0 flex-1 overflow-hidden" />
      </section>
      {isConnected && (!isRunning || problem) && (
        <div className="flex flex-none items-center gap-4 border-line border-t bg-card px-7 py-3">
          <p role="status" className="min-w-0 flex-1 wrap-anywhere">
            {problem ? (
              <span className="text-problem">{problem}</span>
            ) : (
              (detail(session) ?? `${agentName(agent)} isn't running.`)
            )}
          </p>
          {isRunning ? (
            <Button
              onClick={() => {
                setProblem(null);
                screen?.show(terminals, id, setProblem);
              }}
            >
              Try again
            </Button>
          ) : (
            <Button isOff={isAsking} onClick={startAgain}>
              Start again
            </Button>
          )}
        </div>
      )}
    </main>
  );
}
