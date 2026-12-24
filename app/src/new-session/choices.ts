/** What a new session starts with. */

import type {
  Agent,
  AgentModels,
  FolderInfo,
  Mode,
  Model,
  Place,
  Request,
  Screen,
  SessionInfo,
} from "../daemon/api";

const MOST_PROJECTS = 5;

export interface Choices {
  agent: Agent;
  mode: Mode;
  /** `null` leaves the choice to the agent's own settings. */
  model: string | null;
  /** `null` until the user chooses. */
  inWorktree: boolean | null;
  worktreeName: string;
  /** Starts the agent in its own terminal instead of a chat. */
  inTerminal: boolean;
}

/** The same as in the session that is open, or else in the newest one. */
export function suggest(sessions: readonly SessionInfo[], open: SessionInfo | undefined): Choices {
  const example = open ?? newestFirst(sessions)[0];
  const agent = example?.agent ?? "claude";
  return {
    agent,
    mode: example?.mode ?? "auto",
    model: example ? example.model : null,
    inWorktree: null,
    worktreeName: "",
    inTerminal: false,
  };
}

/** The model that was last used with this agent. */
export function lastModel(sessions: readonly SessionInfo[], agent: Agent): string | null {
  return newestFirst(sessions).find((session) => session.agent === agent)?.model ?? null;
}

/** The projects of the latest sessions, starting with that of the open one. */
export function recentProjects(
  sessions: readonly SessionInfo[],
  open: SessionInfo | undefined,
): Place[] {
  const all = [...(open ? [open] : []), ...newestFirst(sessions)].map(({ project }) => project);
  const isFirst = (project: Place, position: number) =>
    all.findIndex(({ host, path }) => host === project.host && path === project.path) === position;
  return all.filter(isFirst).slice(0, MOST_PROJECTS);
}

/** What an agent offers. A model that it no longer lists stays, if it is the chosen one. */
export function modelsOf(
  models: readonly AgentModels[],
  agent: Agent,
  chosen: string | null,
): Model[] {
  const known = models.find((models) => models.agent === agent)?.models ?? [];
  return chosen === null || known.some(({ id }) => id === chosen)
    ? known
    : [...known, { id: chosen, name: chosen, description: "" }];
}

/** Two sessions in one folder change the same files, so the second one gets its own copy. */
export function usesWorktree(choices: Choices, folder: FolderInfo): boolean {
  return folder.is_repository && (choices.inWorktree ?? folder.busy);
}

/** `screen` is what a terminal would look like, and only asked for if there will be one. */
export function toRequest(choices: Choices, folder: FolderInfo, screen: () => Screen): Request {
  const { agent, mode, model, worktreeName, inTerminal } = choices;
  return {
    type: "start_session",
    data: {
      agent,
      mode,
      model,
      effort: null,
      folder: folder.folder,
      workspace: usesWorktree(choices, folder)
        ? { type: "new_worktree", data: { name: worktreeName.trim() || null } }
        : { type: "folder" },
      terminal: inTerminal ? screen() : null,
    },
  };
}

function newestFirst(sessions: readonly SessionInfo[]): SessionInfo[] {
  return [...sessions].sort((a, b) => b.created_at - a.created_at);
}
