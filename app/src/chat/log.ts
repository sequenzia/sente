/** Turns what happened in a session into what its chat shows. */

import type {
  Entry,
  EventKind,
  OpenRequest,
  Sender,
  SessionEvent,
  StopReason,
  ToolOutcome,
  TurnOutcome,
} from "../daemon/api";
import { requestId } from "../sessions";

export interface Tool {
  id: string;
  name: string;
  summary: string;
  output: string;
  /** `null` until it has finished. */
  outcome: ToolOutcome | null;
  /** What the agent's own reviewer decided about it. */
  review: { allowed: boolean; reason: string } | null;
}

export type Item = { key: number } & Content;

type Content =
  /** `origin` says where it came from, unless the user sent it from this app. */
  | { type: "prompt"; text: string; origin: string | null }
  | { type: "reply"; id: string; text: string; isDone: boolean }
  /** Tools that were used one after another. */
  | { type: "tools"; tools: readonly Tool[] }
  /** What became of an approval or a question. The answer is `null` if nobody gave one. */
  | { type: "answer"; about: string; isCode: boolean; answer: string | null; origin: string | null }
  | { type: "note"; text: string; isProblem: boolean };

/** Never changed. What stays the same between two logs is the same object in both. */
export interface Log {
  /** The number of the last event in it. */
  last: number;
  items: readonly Item[];
  /** Approvals and questions without an answer. */
  open: readonly OpenRequest[];
  isTurnRunning: boolean;
  /** The agent has moved to its own terminal, and nothing more is said here. */
  isInTerminal: boolean;
  nextKey: number;
}

export const EMPTY: Log = {
  last: 0,
  items: [],
  open: [],
  isTurnRunning: false,
  isInTerminal: false,
  nextKey: 0,
};

interface Draft extends Log {
  items: Item[];
  open: OpenRequest[];
}

export function add(log: Log, events: readonly SessionEvent[]): Log {
  const draft: Draft = { ...log, items: [...log.items], open: [...log.open] };
  for (const { number, entry } of events) {
    if (number !== null) {
      // Another number is left over from an earlier time that the session was open.
      if (number !== draft.last + 1) {
        continue;
      }
      draft.last = number;
    }
    addEntry(draft, entry);
  }
  return draft;
}

/** Drops everything unfinished, because the daemon sends that again from its start. */
export function withoutUnfinished(log: Log): Log {
  const items = log.items
    .filter((item) => item.type !== "reply" || item.isDone)
    .map((item) => {
      if (item.type !== "tools" || item.tools.every(({ outcome }) => outcome)) {
        return item;
      }
      const tools = item.tools.map((tool) => (tool.outcome ? tool : { ...tool, output: "" }));
      return { ...item, tools };
    });
  return { ...log, items };
}

function addEntry(log: Draft, entry: Entry): void {
  switch (entry.type) {
    case "agent":
      addEvent(log, entry.data);
      break;
    case "prompt":
      log.isTurnRunning = true;
      push(log, { type: "prompt", text: entry.data.text, origin: origin(entry.data.from) });
      break;
    case "option_chosen": {
      const { request, label, from } = entry.data;
      close(log, request, () => label, origin(from));
      break;
    }
    case "questions_answered": {
      const { request, answers, from } = entry.data;
      const given = (id: string) => answers.find(({ question }) => question === id)?.answers;
      // The daemon leaves out answers to secret questions.
      close(log, request, (id) => given(id)?.join(", ") ?? "not shown", origin(from));
      break;
    }
    case "interrupt_asked": {
      const from = origin(entry.data.from);
      note(log, from ? `Stopped ${from}.` : "You stopped this turn.");
      break;
    }
    case "terminal_started":
      if (!log.isInTerminal) {
        log.isInTerminal = true;
        note(log, "The agent runs in its own terminal from here on.");
      }
      break;
    case "agent_stopped":
      endAgent(log, entry.data);
      break;
  }
}

function addEvent(log: Draft, event: EventKind): void {
  switch (event.type) {
    case "login":
      if (event.data === "api_key") {
        note(log, "This session uses an API key, which is billed separately from your plan.", true);
      }
      break;
    case "turn_started":
      log.isTurnRunning = true;
      break;
    case "turn_ended":
      endTurn(log, event.data);
      break;
    case "text_delta": {
      const { item: id, text } = event.data;
      const position = findReply(log, id);
      const reply = log.items[position];
      if (reply?.type === "reply") {
        log.items[position] = { ...reply, text: reply.text + text };
      } else {
        push(log, { type: "reply", id, text, isDone: false });
      }
      break;
    }
    case "text": {
      const { item: id, text } = event.data;
      const position = findReply(log, id);
      const reply = log.items[position];
      if (reply) {
        log.items[position] = { type: "reply", key: reply.key, id, text, isDone: true };
      } else if (text.trim()) {
        push(log, { type: "reply", id, text, isDone: true });
      }
      break;
    }
    case "tool_started": {
      const tool: Tool = { ...event.data, output: "", outcome: null, review: null };
      const last = log.items.at(-1);
      if (last?.type === "tools") {
        log.items[log.items.length - 1] = { ...last, tools: [...last.tools, tool] };
      } else {
        push(log, { type: "tools", tools: [tool] });
      }
      break;
    }
    case "tool_output":
      changeTool(log, event.data.id, (tool) => ({ output: tool.output + event.data.text }));
      break;
    case "tool_finished": {
      const { id, outcome, output } = event.data;
      changeTool(log, id, () => ({ outcome, output }));
      break;
    }
    case "action_reviewed": {
      const { tool, allowed, reason } = event.data;
      const review = { allowed, reason };
      const isShown = tool !== null && changeTool(log, tool, () => ({ review }));
      if (!isShown) {
        note(log, `The agent's reviewer ${allowed ? "allowed" : "blocked"} an action: ${reason}`);
      }
      break;
    }
    case "approval_requested":
      log.open.push({ type: "approval", data: event.data });
      break;
    case "questions_asked":
      log.open.push({ type: "questions", data: event.data });
      break;
    case "request_resolved":
      close(log, event.data.request, () => null, null);
      break;
    case "error": {
      const { message, will_retry } = event.data;
      note(log, will_retry ? `Trying again after an error: ${message}` : message, !will_retry);
      break;
    }
    case "notice":
      note(log, event.data.message);
      break;
  }
}

function endTurn(log: Draft, outcome: TurnOutcome): void {
  log.isTurnRunning = false;
  // An interrupted turn already has a note on who stopped it.
  if (outcome.type === "stopped_by_agent") {
    note(log, `The agent stopped this turn: ${outcome.data.reason}`);
  } else if (outcome.type === "failed") {
    note(log, outcome.data.message, true);
  }
}

function endAgent(log: Draft, reason: StopReason): void {
  log.isTurnRunning = false;
  for (const request of [...log.open]) {
    close(log, requestId(request), () => null, null);
  }
  log.items = log.items.map((item) => {
    if (item.type !== "tools" || item.tools.every(({ outcome }) => outcome)) {
      return item;
    }
    const end = (tool: Tool): Tool => (tool.outcome ? tool : { ...tool, outcome: "interrupted" });
    return { ...item, tools: item.tools.map(end) };
  });
  if (log.isInTerminal) {
    return;
  }
  switch (reason.type) {
    // Nothing the user needs to know. The next prompt starts the agent again.
    case "idle":
    case "moved":
      break;
    case "asked":
      note(log, "The agent was stopped. Your next message starts it again.");
      break;
    case "daemon_lost":
      note(
        log,
        "Sente's background program ended unexpectedly, so the agent was stopped. Your next message starts it again.",
      );
      break;
    // Only happens in a terminal.
    case "terminal_lost":
      break;
    case "exited":
      note(
        log,
        `The agent ended, and your next message starts it again: ${reason.data.message}`,
        true,
      );
      break;
  }
}

/** Replaces a request with what was answered, if it still was open. */
function close(
  log: Draft,
  request: string,
  answer: (question: string) => string | null,
  origin: string | null,
): void {
  const closed = log.open.find((open) => requestId(open) === request);
  if (!closed) {
    return;
  }
  log.open = log.open.filter((open) => open !== closed);
  if (closed.type === "approval") {
    const { summary } = closed.data;
    push(log, { type: "answer", about: summary, isCode: true, answer: answer(""), origin });
    return;
  }
  for (const { id, text } of closed.data.questions) {
    push(log, { type: "answer", about: text, isCode: false, answer: answer(id), origin });
  }
}

function push(log: Draft, content: Content): void {
  log.items.push({ key: log.nextKey, ...content });
  log.nextKey += 1;
}

/** An agent can report a problem twice, as an error and as the end of the turn. */
function note(log: Draft, text: string, isProblem = false): void {
  const last = log.items.at(-1);
  if (last?.type !== "note" || last.text !== text) {
    push(log, { type: "note", text, isProblem });
  }
}

function findReply(log: Draft, id: string): number {
  return log.items.findLastIndex((item) => item.type === "reply" && item.id === id && !item.isDone);
}

/** Returns whether there is such a tool that has not finished yet. */
function changeTool(log: Draft, id: string, change: (tool: Tool) => Partial<Tool>): boolean {
  const isIt = (tool: Tool) => tool.id === id && tool.outcome === null;
  const position = log.items.findLastIndex(
    (item) => item.type === "tools" && item.tools.some(isIt),
  );
  const item = log.items[position];
  if (item?.type !== "tools") {
    return false;
  }
  const tools = item.tools.map((tool) => (isIt(tool) ? { ...tool, ...change(tool) } : tool));
  log.items[position] = { ...item, tools };
  return true;
}

function origin({ client, acts_for }: Sender): string | null {
  if (acts_for === "automation") {
    return `by ${client}`;
  }
  if (client === "app") {
    return null;
  }
  return client === "cli" ? "from the terminal" : `from ${client}`;
}
