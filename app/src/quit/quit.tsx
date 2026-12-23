import { useEffect, useRef, useState } from "react";
import { Button } from "../button";
import type { SessionInfo } from "../daemon/api";
import type { Daemon } from "../daemon/connection";
import { Dialog } from "../dialog";
import { detail, repository, stateName, title } from "../sessions";
import { StateDot } from "../state-mark";
import { listen, type Quitting } from "./quitting";

interface Props {
  daemon: Daemon;
  shell: Quitting;
  sessions: readonly SessionInfo[];
}

/** Waits until the user wants to quit, and asks what to do with agents that are at work. */
export function Quit({ daemon, shell, sessions }: Props) {
  // Which sessions are listed stays the same, so that no button moves when an agent finishes.
  const [asked, setAsked] = useState<readonly string[] | null>(null);
  useEffect(() => {
    listen(daemon, shell, (atWork) => setAsked((before) => before ?? atWork));
  }, [daemon, shell]);
  if (!asked) {
    return null;
  }
  return (
    <QuitDialog
      sessions={sessions.filter(({ id }) => asked.includes(id))}
      onKeep={() => shell.quit()}
      onStop={async () => {
        await daemon.end();
        await shell.quit();
      }}
      onCancel={() => setAsked(null)}
    />
  );
}

interface DialogProps {
  sessions: readonly SessionInfo[];
  onKeep(): void;
  onStop(): void;
  onCancel(): void;
}

export function QuitDialog({ sessions, onKeep, onStop, onCancel }: DialogProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [isStopping, setStopping] = useState(false);
  return (
    <Dialog
      ref={dialog}
      title="Quit Sente?"
      size="w-[560px]"
      firstFocus="[type=submit]"
      isLocked={isStopping}
      onSubmit={() => isStopping || onKeep()}
      onClose={onCancel}
    >
      <div className="flex flex-col gap-3 px-6 pb-5">
        <p>{sessions.length === 1 ? "This agent is" : "These agents are"} still at work:</p>
        <ul className="max-h-56 overflow-y-auto rounded-lg border border-line bg-card px-3.5 py-1.5">
          {sessions.map((session) => (
            <li key={session.id} className="flex items-start gap-2.5 py-1.5">
              <span className="flex pt-[5px]">
                <StateDot state={session.state} />
              </span>
              <span className="min-w-0 flex-1">
                <span className="block truncate font-medium">{title(session)}</span>
                <span className="block truncate text-[13px] text-soft">
                  {repository(session)}, {activity(session)}
                </span>
              </span>
            </li>
          ))}
        </ul>
        <p className="text-soft">
          Agents can carry on without this window. After stopping, your next message continues the
          conversation.
        </p>
      </div>
      <div className="flex justify-end gap-2.5 border-line border-t bg-card px-6 py-4">
        <Button isOff={isStopping} onClick={() => dialog.current?.close()}>
          Cancel
        </Button>
        <Button
          isOff={isStopping}
          isChosen={isStopping}
          onClick={() => {
            setStopping(true);
            onStop();
          }}
        >
          Stop agents and quit
        </Button>
        <Button look="main" type="submit" isOff={isStopping}>
          Keep running and quit
        </Button>
      </div>
    </Dialog>
  );
}

/** An idle agent is only listed for the commands that it left running. */
function activity(session: SessionInfo): string {
  const about = session.state.type === "idle" ? detail(session) : null;
  return (about ?? stateName(session.state)).replace(/^./, (first) => first.toLowerCase());
}
