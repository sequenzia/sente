import { expect, test } from "vitest";
import type { Entry, Sender } from "../daemon/api";
import { agent, approval, numbered, question } from "../testing";
import { add, EMPTY, type Item, type Log, withoutUnfinished } from "./log";

const APP: Sender = { client: "app", acts_for: "person" };
const TERMINAL: Sender = { client: "cli", acts_for: "person" };

const delta = (item: string, text: string) => agent({ type: "text_delta", data: { item, text } });
const reply = (item: string, text: string) => agent({ type: "text", data: { item, text } });
const started = (id: string) =>
  agent({ type: "tool_started", data: { id, name: "Bash", summary: `run ${id}` } });
const printed = (id: string, text: string) => agent({ type: "tool_output", data: { id, text } });
const finished = (id: string, output: string) =>
  agent({ type: "tool_finished", data: { id, outcome: "succeeded", output } });
const asked = (request: string): Entry => {
  const open = approval(request);
  if (open.type !== "approval") {
    throw new Error("not an approval");
  }
  return agent({ type: "approval_requested", data: open.data });
};

const from = (...entries: Entry[]): Log => add(EMPTY, numbered(entries));

const lines = ({ items }: Log): string[] => items.map(line);

function line(item: Item): string {
  switch (item.type) {
    case "prompt":
      return `> ${item.text}${item.origin ? ` (${item.origin})` : ""}`;
    case "reply":
      return item.isDone ? item.text : `${item.text}…`;
    case "tools":
      return item.tools
        .map(({ id, outcome, output }) => `${id} ${outcome ?? "running"} [${output}]`)
        .join(", ");
    case "answer":
      return `${item.about}: ${item.answer}${item.origin ? ` (${item.origin})` : ""}`;
    case "note":
      return item.isProblem ? `! ${item.text}` : item.text;
  }
}

test("the finished text replaces the pieces that were shown before", () => {
  const log = from(delta("a", "Hel"), delta("a", "lo"), delta("b", "Next"));
  expect(lines(log)).toEqual(["Hello…", "Next…"]);
  const done = add(log, numbered([reply("a", "Hello!")]));
  expect(lines(done)).toEqual(["Hello!", "Next…"]);
  expect(done.items.map(({ key }) => key)).toEqual(log.items.map(({ key }) => key));
});

test("a reply never changes again once it is finished", () => {
  const log = from(reply("a", "Cut off"), delta("a", "Something"), delta("a", " else"));
  expect(lines(log)).toEqual(["Cut off", "Something else…"]);
});

test("an empty reply is not shown", () => {
  expect(lines(from(reply("a", "\n")))).toEqual([]);
});

test("what has not changed stays the same object, so that it is not drawn again", () => {
  const log = from(reply("a", "One"), started("1"), delta("b", "Tw"));
  const next = add(log, numbered([delta("b", "o")]));
  expect(next.items.map((item, index) => item === log.items[index])).toEqual([true, true, false]);
  expect(lines(log).at(-1)).toBe("Tw…");
});

test("tools that follow each other are one list, and each gets its own output", () => {
  const log = from(
    started("1"),
    started("2"),
    printed("1", "a"),
    printed("2", "x"),
    printed("1", "b"),
    reply("r", "So far so good."),
    started("3"),
    finished("2", "xyz"),
  );
  expect(lines(log)).toEqual([
    "1 running [ab], 2 succeeded [xyz]",
    "So far so good.",
    "3 running []",
  ]);
});

test("a chat that is loaded in the middle of a reply ends up the same", () => {
  const start = [
    { type: "prompt", data: { text: "Go", from: APP } } as Entry,
    agent({ type: "turn_started" }),
    started("1"),
    printed("1", "line 1\n"),
    delta("a", "Hel"),
  ];
  const end = [
    printed("1", "line 2\n"),
    delta("a", "lo"),
    reply("a", "Hello"),
    finished("1", "line 1\nline 2\n"),
    agent({ type: "turn_ended", data: { type: "completed" } }),
  ];
  const before = from(...start);
  const all = add(before, numbered(end, before.last));

  // The connection was lost. The daemon sends the events after the last one, and then
  // everything unfinished from its start.
  const again = numbered([printed("1", "line 1\n"), delta("a", "Hel")]);
  const loaded = add(add(withoutUnfinished(before), again), numbered(end, before.last));
  expect(lines(loaded)).toEqual(lines(all));
  expect(lines(add(withoutUnfinished(before), again))).toEqual(lines(before));
});

test("events from an earlier time that the session was open are ignored", () => {
  const log = add(EMPTY, numbered([reply("z", "Old news")], 7));
  expect(lines(log)).toEqual([]);
  const events = numbered([reply("a", "One"), reply("b", "Two")]);
  expect(lines(add(add(log, events), events))).toEqual(["One", "Two"]);
});

test("the answer to a request stays in the chat, with where it came from", () => {
  const color = question();
  const secret = question({ id: "s", text: "Password?", secret: true });
  const log = from(
    asked("1"),
    { type: "option_chosen", data: { request: "1", label: "Allow once", from: TERMINAL } },
    agent({ type: "request_resolved", data: { request: "1" } }),
    asked("2"),
    agent({ type: "request_resolved", data: { request: "2" } }),
    agent({ type: "questions_asked", data: { request: "3", questions: [color, secret] } }),
    {
      type: "questions_answered",
      data: { request: "3", answers: [{ question: "q", answers: ["Red", "Blue"] }], from: APP },
    },
  );
  expect(lines(log)).toEqual([
    "git push: Allow once (from the terminal)",
    "git push: null",
    "Red or Blue?: Red, Blue",
    "Password?: not shown",
  ]);
  expect(log.open).toEqual([]);
});

test("when the agent stops, nothing is left running or open", () => {
  const log = from(
    { type: "prompt", data: { text: "Go", from: { client: "lead", acts_for: "automation" } } },
    started("1"),
    asked("2"),
    { type: "agent_stopped", data: { type: "exited", data: { message: "out of memory" } } },
  );
  expect(log.isTurnRunning).toBe(false);
  expect(lines(log)).toEqual([
    "> Go (by lead)",
    "1 interrupted []",
    "git push: null",
    "! The agent ended, and your next message starts it again: out of memory",
  ]);
  const idle = from(reply("a", "Done."), { type: "agent_stopped", data: { type: "idle" } });
  expect(lines(idle)).toEqual(["Done."]);
});

test("a chat that moved to a terminal says so once, and nothing about later starts", () => {
  const start: Entry = { type: "terminal_started", data: { from: APP } };
  const log = from(
    reply("a", "Done."),
    { type: "agent_stopped", data: { type: "moved" } },
    start,
    { type: "agent_stopped", data: { type: "terminal_lost" } },
    start,
    { type: "agent_stopped", data: { type: "exited", data: { message: "bye" } } },
  );
  expect(lines(log)).toEqual(["Done.", "The agent runs in its own terminal from here on."]);
});

test("a question can stay open after its turn has ended", () => {
  const log = from(
    agent({ type: "turn_started" }),
    agent({ type: "questions_asked", data: { request: "1", questions: [question()] } }),
    agent({ type: "turn_ended", data: { type: "completed" } }),
  );
  expect(log.isTurnRunning).toBe(false);
  expect(log.open).toHaveLength(1);
});

test("the reviewer's decision goes with the tool, or into a note", () => {
  const reviewed = (tool: string | null) =>
    agent({ type: "action_reviewed", data: { tool, allowed: false, reason: "too risky" } });
  const log = from(started("1"), reviewed("1"), reviewed("unknown"));
  const [tools, note] = log.items as [Item & { type: "tools" }, Item];
  expect(tools.tools[0]?.review).toEqual({ allowed: false, reason: "too risky" });
  expect(note).toMatchObject({ type: "note", text: expect.stringContaining("too risky") });
});

test("a problem that is reported twice is shown once", () => {
  const log = from(
    agent({ type: "error", data: { message: "no network", will_retry: true } }),
    agent({ type: "error", data: { message: "no network", will_retry: false } }),
    agent({ type: "turn_ended", data: { type: "failed", data: { message: "no network" } } }),
  );
  expect(lines(log)).toEqual(["Trying again after an error: no network", "! no network"]);
});

test("an API key is mentioned, because it costs extra", () => {
  expect(lines(from(agent({ type: "login", data: "subscription" })))).toEqual([]);
  expect(lines(from(agent({ type: "login", data: "api_key" })))[0]).toContain("billed separately");
});
