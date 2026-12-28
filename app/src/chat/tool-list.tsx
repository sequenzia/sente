import { memo, useState } from "react";
import type { Tool } from "./log";

const OUTCOMES = { succeeded: "", failed: "Failed", denied: "Denied", interrupted: "Interrupted" };

interface Props {
  tools: readonly Tool[];
  /** Where the session works. Paths in it are shown without it. */
  folder: string;
  /** The agent cannot continue before the user answers something. */
  isWaiting: boolean;
  /** Called when the user opens a row, to read it. */
  onRead(): void;
}

export const ToolList = memo(function ToolList({ tools, ...props }: Props) {
  return (
    <ul className="overflow-clip rounded-[10px] border border-line bg-card text-[13px]">
      {tools.map((tool) => (
        <ToolRow key={tool.id} tool={tool} {...props} />
      ))}
    </ul>
  );
});

interface RowProps extends Omit<Props, "tools"> {
  tool: Tool;
}

const ToolRow = memo(function ToolRow({ tool, folder, isWaiting, onRead }: RowProps) {
  const [isOpen, setOpen] = useState(false);
  const { name, review, outcome } = tool;
  const summary = shorten(tool.summary, `${folder}/`);
  const output = tool.output.trimEnd();
  const isBlocked = review?.allowed === false;
  const [state, color] = isBlocked
    ? ["Blocked", "text-ink"]
    : outcome
      ? [OUTCOMES[outcome], outcome === "failed" ? "text-problem" : "text-soft"]
      : isWaiting
        ? ["Waiting", "text-waiting"]
        : ["Running", "text-working"];

  function toggle() {
    if (!isOpen) {
      onRead();
    }
    setOpen(!isOpen);
  }

  return (
    <li className="border-line not-first:border-t">
      <button
        type="button"
        aria-expanded={isOpen}
        onClick={toggle}
        className="flex min-h-9 w-full items-start gap-2.5 px-3.5 py-2 text-start hover:bg-raised"
      >
        <Arrow isDown={isOpen} />
        <span className="w-16 flex-none truncate text-soft">{name}</span>
        {/* Without anything to describe, the summary is only the name again. */}
        <span
          className={`min-w-0 flex-1 font-mono ${isOpen ? "whitespace-pre-wrap wrap-anywhere" : "truncate"}`}
        >
          {summary === name ? "" : summary}
        </span>
        <span className={`flex-none ${color}`}>{state}</span>
      </button>
      {isOpen && (
        <div className="flex flex-col gap-2 pt-1 pr-3.5 pb-3.5 pl-[108px]">
          {review && (
            <p className="wrap-anywhere">
              {isBlocked ? "Blocked" : "Allowed"} by the agent's own reviewer: {review.reason}
            </p>
          )}
          {(output || !isBlocked) && (
            <pre className="max-h-96 overflow-y-auto whitespace-pre-wrap wrap-anywhere font-mono text-[12.5px] text-soft leading-[1.55]">
              {output || (outcome ? "No output" : "No output yet")}
            </pre>
          )}
        </div>
      )}
    </li>
  );
});

/** Leaves the folder out of a list of paths. Anything else, such as a command, stays as it is. */
function shorten(summary: string, folder: string): string {
  const paths = summary.split(", ");
  return paths.every((path) => path.startsWith(folder))
    ? paths.map((path) => path.slice(folder.length)).join(", ")
    : summary;
}

function Arrow({ isDown }: { isDown: boolean }) {
  return (
    <svg
      width="10"
      height="10"
      viewBox="0 0 10 10"
      aria-hidden="true"
      className={`mt-[5px] flex-none text-soft ${isDown ? "rotate-90" : ""}`}
    >
      <path
        d="m3.5 1.5 3.5 3.5-3.5 3.5"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}
