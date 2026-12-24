import {
  type KeyboardEvent,
  type MouseEvent,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { Button } from "../button";
import type { FolderList, Place, Reply, Request, Subfolder } from "../daemon/api";
import { messageOf } from "../daemon/connection";
import { inside, matching, split, typed } from "./paths";

interface Props {
  host: string;
  request(request: Request): Promise<Reply>;
  /** Called with `null` while the user is still looking for a folder. */
  onChoose(folder: Place | null): void;
}

/** Starts in the user's home folder. A click on a folder chooses it and shows what is in it. */
export function FolderPicker({ host, request, onChoose }: Props) {
  const [text, setText] = useState("~/");
  const { folder, name } = split(text);
  const { list, problem } = useFolderList(host, folder, request);
  const input = useRef<HTMLInputElement>(null);
  const shown = matching(list?.subfolders ?? [], name);

  // The end of a long path says more than its start.
  useLayoutEffect(() => {
    const field = input.current;
    if (field && field.selectionEnd === text.length) {
      field.scrollLeft = field.scrollWidth;
    }
  }, [text]);

  function change(text: string) {
    setText(text);
    onChoose(null);
  }

  function choose(folder: Place) {
    setText(inside(folder.path));
    onChoose(folder);
  }

  function onClick(event: MouseEvent, { folder }: Subfolder) {
    // The second click of a double click would hit another folder, which has just appeared there.
    if (event.detail < 2) {
      choose(folder);
    }
    // The clicked button is about to go, and the next name can be typed right away.
    input.current?.focus();
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key === "Enter" && !event.nativeEvent.isComposing) {
      event.preventDefault();
      const match = name ? typed(list?.subfolders ?? [], name)?.folder : list?.folder;
      choose(match ?? { host, path: text });
    }
  }

  const note = problem ?? (list && shown.length === 0 ? "No folders in here" : null);
  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2">
      <div className="flex gap-2">
        <input
          ref={input}
          aria-label="Path of the folder"
          autoComplete="off"
          autoCorrect="off"
          autoCapitalize="none"
          spellCheck={false}
          value={text}
          onChange={(event) => change(event.target.value)}
          onKeyDown={onKeyDown}
          className="h-9 min-w-0 flex-1 rounded-lg border border-line bg-card px-3 font-mono text-[13px]"
        />
        <Button
          isOff={!list?.parent}
          onClick={() => list?.parent && change(inside(list.parent.path))}
        >
          Up
        </Button>
      </div>
      <ul
        aria-label="Folders"
        className="min-h-0 flex-1 overflow-y-auto rounded-lg border border-line bg-card p-1"
      >
        {note && (
          <li className={`wrap-anywhere px-2.5 py-1.5 ${problem ? "text-problem" : "text-soft"}`}>
            {note}
          </li>
        )}
        {!problem &&
          shown.map((subfolder) => (
            <li key={subfolder.name}>
              <button
                type="button"
                className="flex w-full items-baseline gap-3 rounded-md px-2.5 py-1.5 text-start hover:bg-raised"
                onClick={(event) => onClick(event, subfolder)}
              >
                <span className="min-w-0 flex-1 truncate">{subfolder.name}</span>
                {subfolder.is_repository && (
                  <span className="flex-none text-[13px] text-soft">Repository</span>
                )}
              </button>
            </li>
          ))}
      </ul>
    </div>
  );
}

interface Found {
  list: FolderList | null;
  problem: string | null;
}

/** Keeps the previous list until the next one is there, so that nothing flickers. */
function useFolderList(
  host: string,
  path: string,
  request: (request: Request) => Promise<Reply>,
): Found {
  const [found, setFound] = useState<Found>({ list: null, problem: null });
  useEffect(() => {
    if (!path) {
      setFound({ list: null, problem: "Type a full path, starting with / or ~" });
      return;
    }
    let isWanted = true;
    request({ type: "list_folders", data: { host, path } }).then(
      (reply) =>
        isWanted && reply.type === "folders" && setFound({ list: reply.data, problem: null }),
      (error) => isWanted && setFound({ list: null, problem: messageOf(error) }),
    );
    return () => {
      isWanted = false;
    };
  }, [host, path, request]);
  return found;
}
