import { type FormEvent, type KeyboardEvent, useEffect, useRef, useState } from "react";
import { Button } from "../button";
import type { Reply, Request, SessionInfo } from "../daemon/api";
import { messageOf } from "../daemon/connection";
import { agentName, isRunning } from "../sessions";

interface Props {
  session: SessionInfo;
  /** A question can stay open after its turn has ended. */
  isTurnRunning: boolean;
  /** Messages that were not sent yet, by session. They are kept while other sessions are open. */
  drafts: Map<string, string>;
  request(request: Request): Promise<Reply>;
}

export function Composer({ session, isTurnRunning, drafts, request }: Props) {
  const box = useRef<HTMLTextAreaElement>(null);
  const [draft, setDraft] = useState(() => drafts.get(session.id) ?? "");
  const [isSending, setSending] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const isWaiting = session.state.type === "needs_you" && isTurnRunning;
  // A new session takes its first message while the agent is still starting.
  const isNew = session.state.type === "starting" && !isTurnRunning;
  const isBusy = isWaiting || (isRunning(session) && !isNew);
  const isClosed = session.worktree?.removed === true;
  const canSend = !isBusy && !isClosed && !isSending && draft.trim() !== "";
  const hint = isClosed
    ? "This session has ended, because its worktree was removed"
    : isWaiting
      ? "Answer above to continue"
      : isBusy
        ? "You can send a message when this turn ends"
        : `Message ${agentName(session.agent)}`;

  // The user has just opened this chat, or has come back to it.
  useEffect(() => box.current?.focus(), []);

  function change(text: string) {
    setDraft(text);
    drafts.set(session.id, text);
  }

  async function ask(wanted: Request): Promise<boolean> {
    setProblem(null);
    try {
      await request(wanted);
      return true;
    } catch (error) {
      setProblem(messageOf(error));
      return false;
    }
  }

  async function send(event: FormEvent) {
    event.preventDefault();
    if (!canSend) {
      return;
    }
    setSending(true);
    // The message stays in the box until the daemon has it, so that it can never get lost.
    if (await ask({ type: "prompt", data: { session: session.id, text: draft.trim() } })) {
      change("");
    }
    setSending(false);
  }

  function onKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key !== "Enter" || event.shiftKey) {
      return;
    }
    event.preventDefault();
    // This Enter only confirms a character, for example in Japanese. WebKit reports it with 229.
    const isTyping = event.nativeEvent.isComposing || event.keyCode === 229;
    if (!isTyping) {
      event.currentTarget.form?.requestSubmit();
    }
  }

  return (
    <div className="mx-auto flex w-full max-w-[816px] flex-none flex-col gap-2 px-7 pb-5">
      {problem && (
        <p role="alert" className="wrap-anywhere text-[13px] text-problem">
          {problem}
        </p>
      )}
      {session.background.length > 0 && (
        <div className="flex items-center gap-3 text-[13px] text-soft">
          <span className="truncate">
            Still running: <code className="text-ink">{session.background.join(", ")}</code>
          </span>
          {!isBusy && (
            <button
              type="button"
              className="flex-none font-medium text-ink underline-offset-3 hover:underline"
              onClick={() => ask({ type: "stop_agent", data: { session: session.id } })}
            >
              {session.background.length === 1 ? "Stop it" : "Stop all"}
            </button>
          )}
        </div>
      )}
      <form
        onSubmit={send}
        className="flex items-end gap-2 rounded-[14px] border border-line bg-card p-2 has-[textarea:focus]:outline-2 has-[textarea:focus]:outline-offset-1 has-[textarea:focus]:outline-working"
      >
        <textarea
          ref={box}
          aria-label="Message"
          rows={1}
          placeholder={hint}
          readOnly={isSending || isClosed}
          value={draft}
          onChange={(event) => change(event.target.value)}
          onKeyDown={onKeyDown}
          className="field-sizing-content max-h-[180px] min-h-9 min-w-0 flex-1 resize-none px-2.5 py-[7px] text-[15px] leading-[22px] placeholder:text-soft focus:outline-none"
        />
        {isBusy ? (
          <Stop onStop={() => ask({ type: "interrupt", data: { session: session.id } })} />
        ) : (
          <Button look="main" type="submit" isOff={!canSend}>
            Send
          </Button>
        )}
      </form>
    </div>
  );
}

/** Shown only while a turn is running, so it starts afresh with each one. */
function Stop({ onStop }: { onStop(): Promise<boolean> }) {
  const [isStopping, setStopping] = useState(false);
  async function stop() {
    setStopping(true);
    if (!(await onStop())) {
      setStopping(false);
    }
  }
  return (
    <Button isOff={isStopping} onClick={stop}>
      {isStopping ? "Stopping…" : "Stop"}
    </Button>
  );
}
