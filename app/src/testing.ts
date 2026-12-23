/** Building blocks for tests. */

import type { Approval, OpenRequest, Question, SessionInfo } from "./daemon/api";

export function session(fields: Partial<SessionInfo> = {}): SessionInfo {
  return {
    id: "a",
    agent: "claude",
    capabilities: { streams_tool_output: false },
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
