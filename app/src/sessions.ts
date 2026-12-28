/** How sessions are named, ordered and described. */

import type { Agent, Mode, OpenRequest, SessionInfo, SessionState } from "./daemon/api";

const STATES: Record<SessionState["type"], { name: string; rank: number }> = {
  needs_you: { name: "Needs you", rank: 0 },
  failed: { name: "Failed", rank: 1 },
  usage_limit: { name: "Usage limit", rank: 1 },
  interrupted: { name: "Interrupted", rank: 2 },
  starting: { name: "Starting", rank: 3 },
  working: { name: "Working", rank: 3 },
  idle: { name: "Idle", rank: 4 },
};

const AGENTS: Record<Agent, string> = { claude: "Claude", codex: "Codex" };

const MODES: Record<Mode, string> = {
  auto: "Auto mode",
  ask: "Asks before acting",
  plan: "Plan only",
};

export function agentName(agent: Agent): string {
  return AGENTS[agent];
}

export function modeName(mode: Mode): string {
  return MODES[mode];
}

export function stateName(session: SessionInfo): string {
  return isStopped(session) ? "Stopped" : STATES[session.state.type].name;
}

/** Nothing has gone wrong, but the agent's process has ended. Idle agents still have one. */
export function isStopped({ state, agent_running }: SessionInfo): boolean {
  return state.type === "idle" && !agent_running;
}

export function isRunning({ state }: SessionInfo): boolean {
  return state.type === "starting" || state.type === "working";
}

/** The agent is at work, or waits for an answer before it goes on. */
export function isInTurn(session: SessionInfo): boolean {
  return isRunning(session) || session.state.type === "needs_you";
}

/** Whether something would be cut off if this session's agent stopped now. */
export function isAtWork(session: SessionInfo): boolean {
  return isInTurn(session) || session.background.length > 0;
}

/** Problems first, then what is running, new replies, and the rest. */
export function inOrder(
  sessions: readonly SessionInfo[],
  unread: ReadonlySet<string>,
): SessionInfo[] {
  const rank = ({ id, state }: SessionInfo) => STATES[state.type].rank - (unread.has(id) ? 0.5 : 0);
  // A running session changes all the time, and should not move each time.
  const time = (session: SessionInfo) =>
    isRunning(session) ? session.created_at : session.changed_at;
  return [...sessions].sort((a, b) => rank(a) - rank(b) || time(b) - time(a));
}

/** Whether an agent that is idle now has finished a turn. One that has only started has not. */
export function hasFinished(before: SessionInfo | undefined): boolean {
  const type = before?.state.type;
  return type === "working" || type === "needs_you";
}

/** Adds the sessions that have finished a turn, and drops those that are at work again. */
export function withNewReplies(
  unread: ReadonlySet<string>,
  before: readonly SessionInfo[],
  after: readonly SessionInfo[],
  open: string | undefined,
): ReadonlySet<string> {
  const earlier = new Map(before.map((session) => [session.id, session]));
  const hasNew = ({ id, state }: SessionInfo) =>
    state.type === "idle" && id !== open && (hasFinished(earlier.get(id)) || unread.has(id));
  const next = after.filter(hasNew).map(({ id }) => id);
  const isSame = next.length === unread.size && next.every((id) => unread.has(id));
  return isSame ? unread : new Set(next);
}

export function title(session: SessionInfo): string {
  return session.title || "New session";
}

export function repository({ project }: SessionInfo): string {
  return folderName(project.path);
}

/** Which copy of the repository the session works in. */
export function place({ folder, project, worktree }: SessionInfo): string {
  if (worktree) {
    return worktree.removed ? `${worktree.branch}, worktree removed` : worktree.branch;
  }
  if (folder.path === project.path) {
    return "main folder";
  }
  return folder.path.startsWith(`${project.path}/`)
    ? folder.path.slice(project.path.length + 1)
    : folderName(folder.path);
}

/** One line on what the session is doing, or why it is not. */
export function detail(session: SessionInfo): string | null {
  const { state, background } = session;
  switch (state.type) {
    case "failed":
      return firstLine(state.data.message);
    case "usage_limit":
      return state.data.resets_at === null
        ? null
        : `Resets ${resetTime(state.data.resets_at, Date.now())}`;
    case "idle":
      return background.length > 0 ? `Still running: ${background.join(", ")}` : null;
    default:
      return session.detail;
  }
}

export function requestId(request: OpenRequest): string {
  return request.data.request;
}

/** How long ago something happened. Both times are in milliseconds. */
export function age(at: number, now: number): string {
  const minutes = Math.floor((now - at) / 60_000);
  if (minutes < 1) {
    return "now";
  }
  if (minutes < 60) {
    return `${minutes} min`;
  }
  const hours = Math.floor(minutes / 60);
  return hours < 24 ? `${hours} h` : `${Math.floor(hours / 24)} d`;
}

/** `at` is in seconds, and `now` in milliseconds. */
export function resetTime(at: number, now: number): string {
  const time = new Date(at * 1000);
  const hour: Intl.DateTimeFormatOptions = { hour: "numeric", minute: "2-digit" };
  const isToday = time.toDateString() === new Date(now).toDateString();
  return isToday
    ? `at ${time.toLocaleTimeString(undefined, hour)}`
    : `on ${time.toLocaleString(undefined, { weekday: "long", ...hour })}`;
}

function firstLine(text: string): string {
  return text.trim().split("\n", 1)[0] ?? "";
}

/** The last part of a path. */
export function folderName(path: string): string {
  return path.split(/[/\\]/).findLast(Boolean) ?? path;
}
