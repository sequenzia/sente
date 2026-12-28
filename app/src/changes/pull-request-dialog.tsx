import { useId, useRef, useState } from "react";
import { Button } from "../button";
import type { Changes, PullRequest, Reply, Request, SessionInfo } from "../daemon/api";
import { messageOf } from "../daemon/connection";
import { Dialog } from "../dialog";
import { visible } from "./patch";
import { type Destination, files, newPullRequest } from "./steps";

interface Props {
  session: SessionInfo;
  changes: Changes;
  /** The daemon refuses if this is no longer so. */
  destination: Destination;
  request(request: Request): Promise<Reply>;
  onOpened(repository: string, pullRequest: PullRequest): void;
  /** Something is no longer as the user saw it. */
  onOutdated(): void;
  onClose(): void;
}

/** Shows everything that others will see, before they can. */
export function PullRequestDialog(props: Props) {
  const { session, changes, request } = props;
  const { branch, into, repository } = props.destination;
  const { onOpened, onOutdated, onClose } = props;
  const dialog = useRef<HTMLDialogElement>(null);
  const [start] = useState(() => newPullRequest(session, changes));
  const [title, setTitle] = useState(start.title);
  const [body, setBody] = useState(start.body);
  const [draft, setDraft] = useState(false);
  const [isOpening, setOpening] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const id = useId();
  const canOpen = title.trim() !== "" && !isOpening;

  async function open() {
    if (!canOpen) {
      return;
    }
    setOpening(true);
    setProblem(null);
    const pullRequest = { title: title.trim(), body, draft, repository, into };
    const data = { session: session.id, new: pullRequest };
    try {
      const reply = await request({ type: "open_pull_request", data });
      if (reply.type === "pull_request") {
        onOpened(repository, reply.data);
        dialog.current?.close();
      }
    } catch (error) {
      setProblem(messageOf(error));
      setOpening(false);
      onOutdated();
    }
  }

  return (
    <Dialog
      ref={dialog}
      title="Open a pull request"
      size="w-[min(560px,88vw)]"
      firstFocus="input"
      isLocked={isOpening}
      onSubmit={open}
      onClose={onClose}
    >
      <div className="flex flex-col gap-3.5 px-6 pb-5">
        <p className="wrap-anywhere text-soft">
          From {visible(branch)} into {visible(into)} of {visible(repository)} on GitHub. Everyone
          who can see that repository can see it.
        </p>
        <div className="flex flex-col gap-1.5">
          <label htmlFor={`${id}title`} className="text-[13px] text-soft">
            Title
          </label>
          <input
            id={`${id}title`}
            type="text"
            autoComplete="off"
            readOnly={isOpening}
            value={title}
            onChange={(event) => setTitle(event.target.value)}
            className="h-9 w-full rounded-lg border border-line bg-card px-3 read-only:opacity-50"
          />
        </div>
        <div className="flex flex-col gap-1.5">
          <label htmlFor={`${id}body`} className="text-[13px] text-soft">
            Text
          </label>
          <textarea
            id={`${id}body`}
            rows={6}
            readOnly={isOpening}
            value={body}
            onChange={(event) => setBody(event.target.value)}
            className="w-full resize-none rounded-lg border border-line bg-card px-3 py-2 leading-5 read-only:opacity-50"
          />
        </div>
        <label className="flex min-h-7 items-center gap-2">
          <input
            type="checkbox"
            disabled={isOpening}
            checked={draft}
            onChange={(event) => setDraft(event.target.checked)}
          />
          Open it as a draft
        </label>
        {changes.uncommitted.length > 0 && (
          <p className="text-soft">
            Not in it: {files(changes.uncommitted.length)} that you have not committed.
          </p>
        )}
        {problem && (
          <p
            role="alert"
            className="wrap-anywhere max-h-36 overflow-y-auto whitespace-pre-wrap text-problem"
          >
            {problem}
          </p>
        )}
      </div>
      <div className="flex justify-end gap-2.5 border-line border-t bg-card px-6 py-4">
        <Button isOff={isOpening} onClick={() => dialog.current?.close()}>
          Cancel
        </Button>
        <Button look="main" type="submit" isOff={!canOpen} isChosen={isOpening}>
          {isOpening ? "Opening…" : "Open pull request"}
        </Button>
      </div>
    </Dialog>
  );
}
