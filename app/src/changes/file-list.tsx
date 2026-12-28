import type { ChangedFile, ChangedLines, Commit } from "../daemon/api";
import { age } from "../sessions";
import { useNow } from "../use-now";
import { kindName, splitPath } from "./files";
import { visible } from "./patch";

interface Props {
  files: readonly ChangedFile[];
  /** The path of the file that is shown. */
  current: string | undefined;
  onPick(path: string): void;
}

export function FileList({ files, current, onPick }: Props) {
  return (
    <ul aria-label="Files" className="flex flex-col gap-0.5">
      {files.map((file) => {
        const { folder, name } = splitPath(file.path);
        const isCurrent = file.path === current;
        return (
          <li
            key={file.path}
            // A list can have thousands of files. The height is that of the button.
            className="flex-none [contain-intrinsic-size:auto_57px] [content-visibility:auto]"
          >
            <button
              type="button"
              aria-current={isCurrent || undefined}
              title={visible(file.path)}
              onClick={() => onPick(file.path)}
              className={`w-full rounded-lg px-2.5 py-2 text-start -outline-offset-2 hover:bg-raised ${isCurrent ? "bg-raised" : ""}`}
            >
              <span className="flex gap-2.5">
                <span className={`flex-1 truncate ${isCurrent ? "font-semibold" : "font-medium"}`}>
                  {name}
                </span>
                <Counts lines={file.lines} />
              </span>
              <span className="flex gap-2.5 text-[13px] text-soft">
                <span className="flex-1 truncate">{folder.slice(0, -1) || "Top folder"}</span>
                <span className="flex-none">{kindName(file)}</span>
              </span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}

export function CommitList({ commits }: { commits: readonly Commit[] }) {
  const now = useNow();
  return (
    <section className="flex flex-col gap-1.5 px-2.5 pt-4.5">
      <h2 className="font-medium text-[13px] text-soft">Commits</h2>
      <ul className="flex flex-col gap-1.5">
        {commits.map(({ id, title, at }) => (
          <li key={id} className="flex gap-2.5">
            <span className="wrap-anywhere min-w-0 flex-1">{visible(title)}</span>
            <span className="flex-none text-[13px] text-soft leading-[21px]">
              {age(at * 1000, now)}
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** How many lines were added and removed. */
export function Counts({ lines }: { lines: ChangedLines | null }) {
  return (
    <span className="flex flex-none gap-1.5 text-[13px] tabular-nums leading-[21px]">
      {!!lines?.added && <span className="text-added">+{lines.added.toLocaleString()}</span>}
      {!!lines?.removed && <span className="text-problem">−{lines.removed.toLocaleString()}</span>}
    </span>
  );
}
