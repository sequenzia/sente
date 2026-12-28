import { useCallback, useLayoutEffect, useState } from "react";
import { Button } from "../button";
import type { ChangedFile, Changes, Reply, Request, Since } from "../daemon/api";
import { Segments } from "../segments";
import { FileChange } from "./file-change";
import { CommitList, FileList } from "./file-list";
import { Loading } from "./loading";
import { visible } from "./patch";
import type { Listed } from "./watch";

interface Props {
  session: string;
  listed: Listed;
  isShown: boolean;
  isConnected: boolean;
  request(request: Request): Promise<Reply>;
  /** The daemon has forgotten the state of the files that is shown here. */
  onOutdated(): void;
}

/** What a session has changed: the files, and one of them at a time. */
export function ChangesView(props: Props) {
  const { session, listed, isShown, isConnected, request, onOutdated } = props;
  const [isPointed, setPointed] = useState(false);
  const [changes, showLatest] = useHeld(listed.changes, isPointed);
  const lookAgain = useCallback(() => {
    showLatest();
    onOutdated();
  }, [showLatest, onOutdated]);
  // Starts with what can be committed. An agent may have committed everything itself.
  const [chosen, setSince] = useState<Since | null>(null);
  const since = chosen ?? (changes?.uncommitted.length ? "last_commit" : "start");
  if (!chosen && isShown && changes && changes.since_start.length > 0) {
    setSince(since);
  }
  const [path, setPath] = useState<string>();

  if (!changes) {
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
  return (
    <section aria-label="Changes" className="flex min-h-0 flex-1">
      <div className="flex w-[clamp(280px,34%,360px)] flex-none flex-col border-line border-r">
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
          className="min-h-0 flex-1 overflow-y-auto px-3 pb-3"
          onPointerEnter={() => setPointed(true)}
          onPointerLeave={() => setPointed(false)}
        >
          <FileList files={files} current={file?.path} onPick={setPath} />
          {since === "start" && changes.commits.length > 0 && (
            <CommitList commits={changes.commits} />
          )}
        </div>
      </div>
      {file ? (
        <FileChange
          key={`${since} ${file.path}`}
          session={session}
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
 * The second value gives that up, for a list that is too old to be of use.
 */
function useHeld(latest: Changes | null, isHeld: boolean): [Changes | null, () => void] {
  const [shown, setShown] = useState(latest);
  useLayoutEffect(() => {
    if (!isHeld) {
      setShown(latest);
    }
  }, [latest, isHeld]);
  const showLatest = useCallback(() => setShown(latest), [latest]);
  return [shown ?? latest, showLatest];
}
