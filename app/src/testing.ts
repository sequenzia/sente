/** Building blocks for tests. */

import type {
  Approval,
  ChangedFile,
  Changes,
  Entry,
  EventKind,
  OpenRequest,
  Question,
  Remote,
  SessionEvent,
  SessionInfo,
} from "./daemon/api";

export function session(fields: Partial<SessionInfo> = {}): SessionInfo {
  return {
    id: "a",
    agent: "claude",
    capabilities: { streams_tool_output: false },
    interface: "chat",
    mode: "ask",
    model: null,
    effort: null,
    project: { host: "local", path: "/code/ferry" },
    folder: { host: "local", path: "/code/ferry" },
    worktree: null,
    title: "Fix the timetable",
    state: { type: "idle" },
    detail: null,
    waiting: [],
    agent_running: true,
    background: [],
    last_event: 1,
    created_at: 0,
    changed_at: 0,
    ...fields,
  };
}

export function approval(request: string, fields: Partial<Approval> = {}): OpenRequest {
  const options: Approval["options"] = [
    { kind: "allow_once", label: "Allow once" },
    { kind: "allow_and_remember", label: "Allow, and always allow `git push` permanently" },
    { kind: "deny", label: "Deny" },
  ];
  return {
    type: "approval",
    data: { request, summary: "git push", reason: null, options, ...fields },
  };
}

export function question(fields: Partial<Question> = {}): Question {
  return {
    id: "q",
    header: "Color",
    text: "Red or Blue?",
    choices: [
      { label: "Red", description: "Like a tomato" },
      { label: "Blue", description: "" },
    ],
    multiple: false,
    free_text: true,
    secret: false,
    ...fields,
  };
}

export function changes(fields: Partial<Changes> = {}): Changes {
  return {
    snapshot: "1",
    branch: "sente/a",
    shared: false,
    commits: [],
    since_start: [],
    uncommitted: [],
    problems: [],
    ...fields,
  };
}

export function remote(fields: Partial<Remote> = {}): Remote {
  return {
    address: "https://example.com/me/ferry.git",
    branch: "sente/a",
    default_branch: "main",
    unpushed: { type: "nothing" },
    refusal: null,
    pull_requests: { type: "available", data: { repository: "me/ferry", open: null } },
    ...fields,
  };
}

export function changedFile(path: string, fields: Partial<ChangedFile> = {}): ChangedFile {
  return { path, kind: { type: "changed" }, lines: { added: 1, removed: 0 }, ...fields };
}

/** Numbers events the way the daemon does. Pieces of something unfinished get no number. */
export function numbered(entries: readonly Entry[], after = 0): SessionEvent[] {
  let last = after;
  return entries.map((entry) => {
    const type = entry.type === "agent" ? entry.data.type : null;
    const number = type === "text_delta" || type === "tool_output" ? null : ++last;
    return { number, at: 0, entry };
  });
}

export function agent(event: EventKind): Entry {
  return { type: "agent", data: event };
}

/** What a user reads in some HTML. */
export function text(html: string): string {
  return html
    .replace(/<[^>]*>/g, " ")
    .replace(/&#x27;/g, "'")
    .replace(/&quot;/g, '"')
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&")
    .replace(/\s+/g, " ")
    .trim();
}
