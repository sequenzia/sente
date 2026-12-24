import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import { Button } from "../button";
import type {
  Agent,
  AgentModels,
  FolderInfo,
  Mode,
  Place,
  Reply,
  Request,
  Screen,
  SessionInfo,
} from "../daemon/api";
import { messageOf } from "../daemon/connection";
import { Dialog } from "../dialog";
import { agentName, folderName, modeName } from "../sessions";
import {
  type Choices,
  lastModel,
  modelsOf,
  recentProjects,
  suggest,
  toRequest,
  usesWorktree,
} from "./choices";
import { FolderPicker } from "./folder-picker";

const LOCAL_HOST = "local";

const AGENTS: readonly Agent[] = ["claude", "codex"];

const MODES: readonly { mode: Mode; about: string }[] = [
  { mode: "auto", about: "The agent's own reviewer checks risky actions" },
  { mode: "ask", about: "You decide about risky actions" },
  { mode: "plan", about: "The agent makes a plan and changes nothing" },
];

interface Props {
  sessions: readonly SessionInfo[];
  models: readonly AgentModels[];
  /** The session that is open. The new one starts out with the same choices. */
  open: SessionInfo | undefined;
  /** What an agent should know about its terminal before it starts. */
  screen(): Screen;
  request(request: Request): Promise<Reply>;
  onStarted(session: string): void;
  onClose(): void;
}

export function NewSession({ sessions, models, open, screen, request, onStarted, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  // Fixed while the dialog is open, so that nothing in it moves when a session changes.
  const [recent] = useState(() => recentProjects(sessions, open));
  const [isBrowsing, setBrowsing] = useState(recent.length === 0);
  const [place, setPlace] = useState<Place | null>(recent[0] ?? null);
  const [choices, setChoices] = useState(() => suggest(sessions, open));
  const [isStarting, setStarting] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const { folder, problem } = useFolder(place, request);

  function change(change: Partial<Choices>) {
    setChoices({ ...choices, ...change });
    setRefusal(null);
  }

  function choose(place: Place | null) {
    setPlace(place);
    setRefusal(null);
  }

  async function start() {
    if (!folder || isStarting) {
      return;
    }
    setStarting(true);
    setRefusal(null);
    try {
      if (!folder.trusted) {
        await request({ type: "trust_folder", data: folder.project });
      }
      const reply = await request(toRequest(choices, folder, screen));
      if (reply.type === "session") {
        // Closed first, because nothing behind an open dialog can get the focus.
        dialog.current?.close();
        onStarted(reply.data.id);
      }
    } catch (error) {
      setRefusal(messageOf(error));
      setStarting(false);
    }
  }

  return (
    <Dialog
      ref={dialog}
      title="New session"
      size="h-[min(680px,calc(100dvh-32px))] w-[min(780px,calc(100vw-32px))]"
      firstFocus="input:checked, input:not([type])"
      isLocked={isStarting}
      onSubmit={start}
      onClose={onClose}
    >
      <div className="grid min-h-0 flex-1 grid-cols-2 gap-x-7 px-6">
        <div className="-mx-1 flex min-h-0 flex-col gap-5 overflow-y-auto px-1 py-1">
          <Group name={isBrowsing ? "Folder" : "Repository"} isTall>
            {isBrowsing ? (
              <FolderPicker host={LOCAL_HOST} request={request} onChoose={choose} />
            ) : (
              // Only as tall as its content, so that the button below is always next to it.
              <div className="-m-1 min-h-0 space-y-1.5 overflow-y-auto p-1">
                {recent.map((project) => (
                  <Option
                    key={`${project.host} ${project.path}`}
                    group="project"
                    name={folderName(project.path)}
                    hint={project.path}
                    isChosen={project === place}
                    onChoose={() => choose(project)}
                  />
                ))}
              </div>
            )}
            {recent.length > 0 && (
              <Button
                look={isBrowsing ? "quiet" : "plain"}
                onClick={() => {
                  choose(isBrowsing ? (recent[0] ?? null) : null);
                  setBrowsing(!isBrowsing);
                }}
              >
                {isBrowsing ? "Choose a recent repository" : "Choose another folder"}
              </Button>
            )}
          </Group>
          <Workspace choices={choices} folder={folder} onChange={change} />
        </div>
        <div className="-mx-1 flex min-h-0 flex-col gap-5 overflow-y-auto px-1 py-1">
          <Group name="Agent">
            <div className="grid grid-cols-2 gap-1.5">
              {AGENTS.map((agent) => (
                <Option
                  key={agent}
                  group="agent"
                  name={agentName(agent)}
                  isChosen={agent === choices.agent}
                  onChoose={() => change({ agent, model: lastModel(sessions, agent) })}
                />
              ))}
            </div>
          </Group>
          <Group name="Interface">
            <div className="grid grid-cols-2 gap-1.5">
              <Option
                group="interface"
                name="Chat"
                isChosen={!choices.inTerminal}
                onChoose={() => change({ inTerminal: false })}
              />
              <Option
                group="interface"
                name="Its own terminal"
                isChosen={choices.inTerminal}
                onChoose={() => change({ inTerminal: true })}
              />
            </div>
          </Group>
          <ModelChoice choices={choices} models={models} onChange={change} />
          <Group name="Mode">
            {MODES.map(({ mode, about }) => (
              <Option
                key={mode}
                group="mode"
                name={modeName(mode)}
                about={about}
                isChosen={mode === choices.mode}
                onChoose={() => change({ mode })}
              />
            ))}
          </Group>
        </div>
      </div>
      <div className="mt-4 flex h-[84px] flex-none items-center gap-4 border-line border-t bg-card px-6">
        <div role="status" className="line-clamp-3 min-w-0 flex-1 wrap-anywhere text-[13px]">
          <About
            folder={folder}
            problem={refusal ?? problem}
            hasPlace={place !== null}
            inWorktree={folder !== null && usesWorktree(choices, folder)}
          />
        </div>
        <Button isOff={isStarting} onClick={() => dialog.current?.close()}>
          Cancel
        </Button>
        <Button look="main" type="submit" isOff={!folder || isStarting}>
          {isStarting ? "Starting…" : folder?.trusted === false ? "Trust and start" : "Start"}
        </Button>
      </div>
    </Dialog>
  );
}

interface AboutProps {
  folder: FolderInfo | null;
  problem: string | null;
  hasPlace: boolean;
  inWorktree: boolean;
}

/** What the user should know before starting. */
function About({ folder, problem, hasPlace, inWorktree }: AboutProps) {
  if (problem) {
    return <span className="text-problem">{problem}</span>;
  }
  if (!folder) {
    return <span className="text-soft">{hasPlace ? "" : "Choose a folder to work in."}</span>;
  }
  if (folder.trusted) {
    return (
      <span className="text-soft">
        Works in {inWorktree && "a new worktree of "}
        {folder.folder.path}
      </span>
    );
  }
  return (
    <>
      <strong className="font-semibold">Do you trust {folderName(folder.project.path)}?</strong>{" "}
      Agents can run code from it without asking, such as its hooks and settings.{" "}
      {/* Last, because a long path is cut off. */}
      <span className="text-soft">{folder.project.path}</span>
    </>
  );
}

interface PartProps {
  choices: Choices;
  onChange(change: Partial<Choices>): void;
}

function ModelChoice({
  choices: { agent, model },
  models,
  onChange,
}: PartProps & { models: readonly AgentModels[] }) {
  const id = useId();
  const offered = modelsOf(models, agent, model);
  const isUnknown = !models.some((models) => models.agent === agent);
  const about = isUnknown
    ? `${agentName(agent)} lists its models here once it has run`
    : model === null
      ? "The one from your own settings"
      : offered.find(({ id }) => id === model)?.description;
  return (
    <div className="flex flex-col gap-1.5">
      <label htmlFor={id} className="font-medium text-[13px] text-soft">
        Model
      </label>
      <select
        id={id}
        value={model ?? ""}
        onChange={(event) => onChange({ model: event.target.value || null })}
        className="h-9 w-full rounded-lg border border-line bg-card px-2.5"
      >
        <option value="">Default</option>
        {offered.map(({ id, name }) => (
          <option key={id} value={id}>
            {name}
          </option>
        ))}
      </select>
      <span className="min-h-5 text-[13px] text-soft">{about}</span>
    </div>
  );
}

function Workspace({ choices, folder, onChange }: PartProps & { folder: FolderInfo | null }) {
  const inWorktree = folder !== null && usesWorktree(choices, folder);
  const canHaveWorktree = folder?.is_repository !== false;
  return (
    <Group name="Where it works">
      <Option
        group="workspace"
        name="In the folder itself"
        about={
          folder?.busy
            ? "Another session is active here right now"
            : "You see every change right away"
        }
        isChosen={!inWorktree}
        onChoose={() => onChange({ inWorktree: false })}
      />
      <Option
        group="workspace"
        name="In a new worktree"
        about={
          canHaveWorktree
            ? "A copy of the last commit, on its own branch"
            : "Only possible in a Git repository"
        }
        isChosen={inWorktree}
        isOff={!canHaveWorktree}
        onChoose={() => onChange({ inWorktree: true })}
      />
      <input
        aria-label="Name of the worktree"
        placeholder="Name, if you want to choose one"
        autoComplete="off"
        autoCorrect="off"
        autoCapitalize="none"
        spellCheck={false}
        type="text"
        disabled={!inWorktree}
        value={choices.worktreeName}
        onChange={(event) => onChange({ worktreeName: event.target.value })}
        className="h-9 w-full rounded-lg border border-line bg-card px-3 placeholder:text-soft disabled:opacity-50"
      />
    </Group>
  );
}

interface GroupProps {
  name: string;
  /** Takes the height that is left. */
  isTall?: boolean;
  children: ReactNode;
}

/** Not a fieldset, whose legend WebKit counts twice in a flex box. */
function Group({ name, isTall = false, children }: GroupProps) {
  const id = useId();
  return (
    // biome-ignore lint/a11y/useSemanticElements: see above
    <div
      role="group"
      aria-labelledby={id}
      className={`flex flex-col gap-1.5 ${isTall ? "min-h-52 flex-1" : "flex-none"}`}
    >
      <span id={id} className="font-medium text-[13px] text-soft">
        {name}
      </span>
      {children}
    </div>
  );
}

interface OptionProps {
  /** Only one option of a group can be chosen. */
  group: string;
  name: string;
  /** Shown beside the name, as far as there is space. */
  hint?: string;
  about?: string;
  isChosen: boolean;
  isOff?: boolean;
  onChoose(): void;
}

function Option({ group, name, hint, about, isChosen, isOff = false, onChoose }: OptionProps) {
  return (
    <label
      className={`flex gap-2.5 rounded-lg border bg-card px-3 py-2 has-focus-visible:outline-2 has-focus-visible:outline-working ${isChosen ? "border-ink" : "border-line"} ${isOff ? "opacity-50" : "hover:bg-raised"}`}
    >
      <input
        type="radio"
        name={group}
        className="mt-[3px] flex-none focus-visible:outline-none"
        checked={isChosen}
        disabled={isOff}
        onChange={onChoose}
      />
      <span className="min-w-0">
        <span className="flex items-baseline gap-2.5">
          <span className="max-w-full flex-none truncate font-medium">{name}</span>
          {hint && (
            <span title={hint} className="truncate text-[13px] text-soft">
              {hint}
            </span>
          )}
        </span>
        {about && <span className="block text-[13px] text-soft">{about}</span>}
      </span>
    </label>
  );
}

interface Found {
  folder: FolderInfo | null;
  problem: string | null;
}

/** What the daemon knows about the chosen folder. */
function useFolder(place: Place | null, request: (request: Request) => Promise<Reply>): Found {
  const [found, setFound] = useState<Found>({ folder: null, problem: null });
  useEffect(() => {
    setFound({ folder: null, problem: null });
    if (!place) {
      return;
    }
    let isWanted = true;
    request({ type: "inspect_folder", data: place }).then(
      (reply) =>
        isWanted && reply.type === "folder" && setFound({ folder: reply.data, problem: null }),
      (error) => isWanted && setFound({ folder: null, problem: messageOf(error) }),
    );
    return () => {
      isWanted = false;
    };
  }, [place, request]);
  return found;
}
