import { useRef, useState } from "react";
import { Button } from "../button";
import type { Reply, Request, Screen, SessionInfo } from "../daemon/api";
import { messageOf } from "../daemon/connection";
import { Dialog } from "../dialog";
import { agentName, isAtWork } from "../sessions";

interface Props {
  session: SessionInfo;
  /** The user has typed a message and not sent it. */
  hasDraft: boolean;
  /** What the agent should know about its terminal before it starts. */
  screen(): Screen;
  request(request: Request): Promise<Reply>;
  onClose(): void;
}

/** Asks before a chat moves to the terminal. The page shows that instead once it has moved. */
export function MoveDialog({ session, hasDraft, screen, request, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  // Fixed, so that the button keeps its meaning. The daemon refuses if anything has started since.
  const [work] = useState(() => workOf(session));
  const [isMoving, setMoving] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  async function move() {
    if (isMoving) {
      return;
    }
    setMoving(true);
    setProblem(null);
    const data = { session: session.id, screen: screen(), stop_work: work !== null };
    try {
      await request({ type: "move_to_terminal", data });
    } catch (error) {
      setProblem(messageOf(error));
      setMoving(false);
    }
  }

  return (
    <Dialog
      ref={dialog}
      title="Open this chat in the terminal?"
      size="w-[520px]"
      firstFocus={work ? "[type=button]" : "[type=submit]"}
      isLocked={isMoving}
      onSubmit={move}
      onClose={onClose}
    >
      <div className="flex flex-col gap-3 px-6 pb-5">
        <p>
          {agentName(session.agent)} continues the conversation in its own terminal. You can still
          read the chat, but not move back to it.
        </p>
        {work && <p className="line-clamp-4 wrap-anywhere font-medium">{work}</p>}
        {hasDraft && <p className="text-soft">The message that you have not sent stays behind.</p>}
        {problem && (
          <p role="alert" className="wrap-anywhere text-problem">
            {problem}
          </p>
        )}
      </div>
      <div className="flex justify-end gap-2.5 border-line border-t bg-card px-6 py-4">
        <Button isOff={isMoving} onClick={() => dialog.current?.close()}>
          Cancel
        </Button>
        <Button look="main" type="submit" isOff={isMoving} isChosen={isMoving}>
          {work ? "Stop and open in terminal" : "Open in terminal"}
        </Button>
      </div>
    </Dialog>
  );
}

/** What ends with the chat, because only one process may write to a conversation. */
function workOf(session: SessionInfo): string | null {
  if (!isAtWork(session)) {
    return null;
  }
  const { background, state } = session;
  return state.type === "idle"
    ? `This stops what is still running: ${background.join(", ")}`
    : `${agentName(session.agent)} is still at work. This stops the turn.`;
}
