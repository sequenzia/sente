import { memo, useEffect, useMemo, useState } from "react";
import type { Change, ChangedFile, Reply, Request, Since } from "../daemon/api";
import { RefusedError } from "../daemon/connection";
import { Counts } from "./file-list";
import { describe, kindName, splitPath } from "./files";
import { Loading } from "./loading";
import { type Line, type Part, readPatch } from "./patch";
import { countRows, TAB, useColumns } from "./rows";

/** Lines are drawn in blocks of this size, and only near the visible part of the page. */
const BLOCK = 100;
const ROW_HEIGHT = 20;
const GRID = "grid grid-cols-[var(--numbers)_var(--numbers)_24px_minmax(0,1fr)_16px]";

interface Props {
  session: string;
  snapshot: string;
  since: Since;
  file: ChangedFile;
  isConnected: boolean;
  request(request: Request): Promise<Reply>;
  /** The daemon no longer has this snapshot. */
  onOutdated(): void;
}

/** What changed in one file. Give it the path as its key, so that another file starts at its top. */
export function FileChange({ file, ...props }: Props) {
  const { change, problem } = useChange({ ...props, path: file.path });
  const { folder, name } = splitPath(file.path);
  return (
    <div className="flex min-w-0 flex-1 flex-col">
      <div className="flex min-h-12 flex-none items-center gap-3 border-line border-b px-5 py-1.5">
        <h2 className="wrap-anywhere min-w-0 flex-1">
          <span className="text-soft">{folder}</span>
          <span className="font-semibold">{name}</span>
        </h2>
        <span className="flex-none text-[13px] text-soft">{kindName(file)}</span>
        <Counts lines={file.lines} />
      </div>
      <section
        aria-label="Changed lines"
        aria-busy={!change && !problem}
        // biome-ignore lint/a11y/noNoninteractiveTabindex: lets the keyboard scroll it
        tabIndex={0}
        className="min-h-0 flex-1 overflow-y-auto bg-card focus-visible:-outline-offset-2"
      >
        {problem && (
          <p role="alert" className="wrap-anywhere px-5 py-3 text-problem">
            {problem}
          </p>
        )}
        {!change && !problem && <Loading>Reading the change…</Loading>}
        {change && <ChangedContent file={file} change={change} />}
      </section>
    </div>
  );
}

export function ChangedContent({ file, change }: { file: ChangedFile; change: Change }) {
  const patch = change.type === "text" ? change.data.patch : "";
  const parts = useMemo(() => readPatch(patch), [patch]);
  const last = parts.at(-1)?.lines.at(-1);
  const digits = Math.max(3, String(Math.max(last?.before ?? 0, last?.after ?? 0)).length);
  const { line, ruler, columns } = useColumns();
  return (
    <>
      {describe(file, change).map((note) => (
        <p key={note} className="wrap-anywhere px-5 py-3 text-soft">
          {note}
        </p>
      ))}
      <div
        className="relative overflow-x-clip font-mono text-[12.5px] leading-5"
        style={{ "--numbers": `calc(${digits}ch + 14px)`, tabSize: TAB } as React.CSSProperties}
      >
        <div ref={ruler} className="invisible absolute w-[100ch]" />
        <div className={GRID}>
          <div ref={line} className="col-start-4" />
        </div>
        {parts.map((part, index) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: a part has nothing else that names it
          <ChangedPart key={index} part={part} columns={columns} />
        ))}
      </div>
    </>
  );
}

const ChangedPart = memo(function ChangedPart(props: { part: Part; columns: number }) {
  const { part, columns } = props;
  const { skipped, near, lines } = part;
  const blocks = useMemo(
    () =>
      Array.from({ length: Math.ceil(lines.length / BLOCK) }, (_, index) =>
        lines.slice(index * BLOCK, (index + 1) * BLOCK),
      ),
    [lines],
  );
  return (
    <>
      {skipped > 0 && (
        <p className="flex gap-3 bg-ground py-1 ps-[calc(2*var(--numbers)+24px)] pe-4 text-soft text-xs">
          <span className="flex-none font-sans">
            {skipped === 1 ? "1 line" : `${skipped.toLocaleString()} lines`} not changed
          </span>
          <span className="truncate">{near}</span>
        </p>
      )}
      {blocks.map((block, index) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: a block has nothing else that names it
        <Block key={index} lines={block} columns={columns} />
      ))}
    </>
  );
});

const LOOKS: Record<Line["type"], { row: string; sign: string; mark: string }> = {
  same: { row: "", sign: "", mark: "" },
  added: { row: "bg-added-ground", sign: "text-added", mark: "+" },
  removed: { row: "bg-removed-ground", sign: "text-problem", mark: "−" },
};

function Block({ lines, columns }: { lines: readonly Line[]; columns: number }) {
  const rows = useMemo(
    () => lines.reduce((sum, { text }) => sum + countRows(text, columns), 0),
    [lines, columns],
  );
  return (
    <div
      className="[content-visibility:auto]"
      style={{ containIntrinsicSize: `auto none auto ${rows * ROW_HEIGHT}px` }}
    >
      <Lines lines={lines} />
    </div>
  );
}

const Lines = memo(function Lines({ lines }: { lines: readonly Line[] }) {
  return lines.map(({ type, before, after, text, isCutOff }) => {
    const { row, sign, mark } = LOOKS[type];
    return (
      <div key={`${before} ${after}`} className={`${GRID} ${row}`}>
        <span className="select-none text-end text-soft">{before}</span>
        <span className="select-none text-end text-soft">{after}</span>
        <span className={`select-none text-center font-semibold ${sign}`}>{mark}</span>
        <code className="wrap-anywhere whitespace-pre-wrap">
          {text}
          {isCutOff && (
            <span className="select-none font-sans text-soft"> (no line break at the end)</span>
          )}
        </code>
      </div>
    );
  });
});

interface Wanted extends Omit<Props, "file"> {
  path: string;
}

/** Loads one file's change. While it loads the next state of the same file, it returns the last. */
function useChange(wanted: Wanted): { change: Change | null; problem: string | null } {
  const { session, snapshot, since, path, isConnected, request, onOutdated } = wanted;
  const [change, setChange] = useState<Change | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  useEffect(() => {
    if (!isConnected) {
      return;
    }
    let isWanted = true;
    const load = async () => {
      try {
        const data = { session, snapshot, since, path };
        const reply = await request({ type: "show_change", data });
        if (isWanted && reply.type === "change") {
          setChange(reply.data);
          setProblem(null);
        }
      } catch (error) {
        if (!isWanted || !(error instanceof RefusedError)) {
          return;
        }
        if (error.code === "changed_since") {
          onOutdated();
        } else {
          setProblem(error.message);
        }
      }
    };
    void load();
    return () => {
      isWanted = false;
    };
  }, [session, snapshot, since, path, isConnected, request, onOutdated]);
  return { change, problem };
}
