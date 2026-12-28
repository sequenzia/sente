import { useCallback, useLayoutEffect, useState } from "react";
import { Button } from "../button";
import type { ChangedFile, Changes, Reply, Request, SessionInfo, Since } from "../daemon/api";
import { Segments } from "../segments";
import { FileChange } from "./file-change";
import { CommitList, FileList } from "./file-list";
import { Loading } from "./loading";
import { visible } from "./patch";
import { PullRequestDialog } from "./pull-request-dialog";
import { type CommitDraft, type Destination, destinationOf } from "./steps";
import { StepsPanel } from "./steps-panel";
import { useSteps } from "./use-steps";
import type { Known, Watch } from "./watch";

interface Props {
  session: SessionInfo;
  listed: Known<Changes>;
  watch: Watch<Changes>;
  /** Commits that are not finished yet, by session. */
  drafts: Map<string, CommitDraft>;
  isShown: boolean;
  isConnected: boolean;
  request(request: Request): Promise<Reply>;
}

/** What a session has changed: the files, one of them at a time, and what can be done with them. */
export function ChangesView(props: Props) {
  const { session, listed, watch, drafts, isShown, isConnected, request } = props;
  const [isPointed, setPointed] = useState(false);
  const [changes, show] = useHeld(listed.value, isPointed);
  const lookAgain = useCallback(async () => {
    show(watch.known.value);
    await watch.refresh();
    show(watch.known.value);
  }, [show, watch]);
  // Starts with what can be committed. An agent may have committed everything itself.
  const [chosen, setSince] = useState<Since | null>(null);
  const since = chosen ?? (changes?.uncommitted.length ? "last_commit" : "start");
  if (!chosen && isShown && changes && changes.since_start.length > 0) {
    setSince(since);
  }
  const [path, setPath] = useState<string>();
  /** Of the pull request that the user is about to open. */
  const [destination, setDestination] = useState<Destination | null>(null);
  const publishing = useSteps({
    session,
    changes,
    drafts,
    isConnected,
    request,
    onCommitted: (changes) => {
      watch.tell(changes);
      show(changes);
    },
    onOutdated: lookAgain,
  });

  if (!changes || !publishing) {
    return listed.problem ? (
      <p role="alert" className="wrap-anywhere p-7">
        {listed.problem}
      </p>
    ) : (
      <Loading>Reading the changes…</Loading>
    );
  }
  const files = since === "start" ? changes.since_start : changes.uncommitted;
  const file = files.find((file) => file.path === path) ?? files[0];
  const { server, leftOut, isBusy, toggle } = publishing;
  return (
    <section aria-label="Changes" className="flex min-h-0 flex-1">
      <div className="flex w-[clamp(280px,34%,360px)] flex-none flex-col overflow-y-auto border-line border-r">
        <div className="flex flex-none flex-col gap-2 px-3 py-3">
          <Segments
            label="Which changes"
            segments={[
              { value: "last_commit", name: "Not committed", count: changes.uncommitted.length },
              { value: "start", name: "Since the start", count: changes.since_start.length },
            ]}
            value={since}
            onChange={setSince}
          />
          <Notes changes={changes} problem={listed.problem} />
        </div>
        <div
          className="min-h-36 flex-1 overflow-y-auto px-3 pb-3"
          onPointerEnter={() => setPointed(true)}
          onPointerLeave={() => setPointed(false)}
        >
          <FileList
            files={files}
            current={file?.path}
            onPick={setPath}
            choice={
              since === "last_commit" ? { leftOut, isLocked: isBusy, onToggle: toggle } : undefined
            }
          />
          {since === "start" && changes.commits.length > 0 && (
            <CommitList commits={changes.commits} />
          )}
        </div>
        <StepsPanel
          publishing={publishing}
          isEmpty={changes.uncommitted.length === 0}
          onPullRequest={() => setDestination(destinationOf(server))}
        />
      </div>
      {file ? (
        <FileChange
          key={`${since} ${file.path}`}
          session={session.id}
          snapshot={changes.snapshot}
          since={since}
          file={file}
          isConnected={isConnected}
          request={request}
          onOutdated={lookAgain}
        />
      ) : (
        <NoFiles since={since} others={otherFiles(changes, since)} onShowAll={setSince} />
      )}
      {destination && (
        <PullRequestDialog
          session={session}
          changes={changes}
          // It stays open while the server is asked again after a problem.
          destination={destinationOf(server) ?? destination}
          request={request}
          onOpened={publishing.opened}
          onOutdated={publishing.askAgain}
          onClose={() => setDestination(null)}
        />
      )}
    </section>
  );
}

function otherFiles(changes: Changes, since: Since): readonly ChangedFile[] {
  return since === "start" ? changes.uncommitted : changes.since_start;
}

function Notes({ changes, problem }: { changes: Changes; problem: string | null }) {
  const hasFiles = changes.since_start.length + changes.uncommitted.length > 0;
  return (
    <>
      {changes.shared && hasFiles && (
        <p className="px-1 text-[13px] text-soft">
          This session works in your main folder, so changes that you or others made there are
          included.
        </p>
      )}
      {changes.problems.length > 0 && (
        <div className="px-1 text-[13px] text-problem">
          Git could not read everything:
          <ul className="wrap-anywhere max-h-24 overflow-y-auto">
            {changes.problems.map((problem) => (
              <li key={problem}>{visible(problem)}</li>
            ))}
          </ul>
        </div>
      )}
      {problem && (
        <p role="alert" className="wrap-anywhere px-1 text-[13px] text-problem">
          {problem}
        </p>
      )}
    </>
  );
}

interface NoFilesProps {
  since: Since;
  others: readonly ChangedFile[];
  onShowAll(since: Since): void;
}

function NoFiles({ since, others, onShowAll }: NoFilesProps) {
  const [title, text] =
    others.length === 0
      ? ["No changes", "No files have changed since this session started."]
      : since === "start"
        ? ["No changes since the start", "The files are as they were when this session started."]
        : ["Everything is committed", "New changes appear here."];
  return (
    <div className="flex min-w-0 flex-1 flex-col items-start gap-1.5 bg-card p-7">
      <p className="font-semibold text-[15px]">{title}</p>
      <p className="text-soft">{text}</p>
      {since === "last_commit" && others.length > 0 && (
        <div className="pt-2">
          <Button onClick={() => onShowAll("start")}>Show everything since the start</Button>
        </div>
      )}
    </div>
  );
}

/**
 * Keeps the list as it is while the pointer is on it, so that no other file moves under a click.
 * The second value shows another one anyway, for someone who is waiting for it.
 */
function useHeld(
  latest: Changes | null,
  isHeld: boolean,
): [Changes | null, (changes: Changes | null) => void] {
  const [shown, setShown] = useState(latest);
  useLayoutEffect(() => {
    if (!isHeld) {
      setShown(latest);
    }
  }, [latest, isHeld]);
  return [shown ?? latest, setShown];
}
