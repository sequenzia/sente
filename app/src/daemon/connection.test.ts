import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { agent, numbered, session } from "../testing";
import type { ClientMessage, Reply } from "./api";
import { Daemon, RefusedError, type Shell, type Update } from "./connection";

/** Stands in for the window, and lets a test speak for the daemon. */
class TestShell implements Shell {
  sent: ClientMessage[] = [];
  connections: ((update: Update) => void)[] = [];
  failure: string | null = null;

  async connect(onUpdate: (update: Update) => void): Promise<void> {
    if (this.failure) {
      throw this.failure;
    }
    this.connections.push(onUpdate);
  }

  async send(message: ClientMessage): Promise<void> {
    this.sent.push(message);
  }

  tell(update: Update): void {
    this.connections.at(-1)?.(update);
  }

  answer(reply: Reply): void {
    const id = this.sent.at(-1)?.id ?? 0;
    this.tell({ type: "message", data: { type: "reply", data: { id, reply } } });
  }
}

const EMPTY: Reply = { type: "overview", data: { sessions: [], usage: [], models: [] } };

let shell: TestShell;
let daemon: Daemon;
let frames: (() => void)[];

async function connected(overview = EMPTY): Promise<void> {
  const connecting = daemon.connect();
  await vi.waitFor(() => expect(shell.sent.at(-1)?.request.type).toBe("watch_sessions"));
  shell.answer(overview);
  await connecting;
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  shell = new TestShell();
  daemon = new Daemon(shell, (run) => frames.push(run));
  frames = [];
});

afterEach(() => {
  vi.useRealTimers();
});

test("changes replace what the overview said", async () => {
  const old = session({ id: "a", state: { type: "working" } });
  await connected({
    type: "overview",
    data: { sessions: [old, session({ id: "b" })], usage: [], models: [] },
  });
  expect(daemon.snapshot().status.type).toBe("connected");

  const changed = { ...old, state: { type: "idle" as const } };
  shell.tell({ type: "message", data: { type: "session", data: changed } });
  const added = session({ id: "c" });
  shell.tell({ type: "message", data: { type: "session", data: added } });
  const { sessions } = daemon.snapshot();
  expect(sessions.map(({ id }) => id).sort()).toEqual(["a", "b", "c"]);
  expect(sessions.find(({ id }) => id === "a")).toBe(changed);
});

test("each request gets its own answer", async () => {
  await connected();
  const first = daemon.request({ type: "stop_agent", data: { session: "a" } });
  const second = daemon.request({ type: "stop_agent", data: { session: "b" } });
  const [, one, two] = shell.sent.map(({ id }) => id);
  const error = { code: "already_resolved" as const, message: "Too late." };
  shell.tell({ type: "message", data: { type: "refused", data: { id: two ?? 0, error } } });
  shell.tell({
    type: "message",
    data: { type: "reply", data: { id: one ?? 0, reply: { type: "done" } } },
  });
  await expect(second).rejects.toEqual(new RefusedError("already_resolved", "Too late."));
  await expect(first).resolves.toEqual({ type: "done" });
});

test("a lost connection is opened again, and nothing waits forever", async () => {
  await connected({
    type: "overview",
    data: { sessions: [session({ id: "a" })], usage: [], models: [] },
  });
  const unanswered = daemon.request({ type: "stop_agent", data: { session: "a" } });
  vi.setSystemTime(Date.now() + 60_000);
  shell.tell({ type: "closed" });
  await expect(unanswered).rejects.toThrow("lost");
  // The sessions stay on screen in the meantime.
  expect(daemon.snapshot()).toMatchObject({ status: { type: "connecting" }, sessions: [{}] });
  expect(shell.connections).toHaveLength(2);

  await vi.waitFor(() => expect(shell.sent.at(-1)?.request.type).toBe("watch_sessions"));
  shell.answer(EMPTY);
  expect(daemon.snapshot()).toMatchObject({ status: { type: "connected" }, sessions: [] });
});

test("a daemon that keeps ending is not started over and over", async () => {
  await connected();
  shell.tell({ type: "closed" });
  expect(daemon.snapshot().status.type).toBe("failed");
  expect(shell.connections).toHaveLength(1);
});

test("a failed start is shown and can be tried again", async () => {
  shell.failure = "the daemon did not start";
  await daemon.connect();
  expect(daemon.snapshot().status).toEqual({ type: "failed", message: "the daemon did not start" });
  shell.failure = null;
  await connected();
  expect(daemon.snapshot().status.type).toBe("connected");
});

const say = (item: string, text: string) => agent({ type: "text", data: { item, text } });
const texts = () =>
  daemon.snapshot().chat?.log.items.map((item) => (item.type === "reply" ? item.text : item.type));
const tellEvents = (id: string, events: ReturnType<typeof numbered>) =>
  shell.tell({ type: "message", data: { type: "events", data: { session: id, events } } });

test("only the open session's events are shown, and opening another closes it", async () => {
  await connected();
  daemon.open("a");
  expect(shell.sent.at(-1)?.request).toEqual({
    type: "open_session",
    data: { session: "a", after: 0 },
  });
  tellEvents("a", numbered([say("1", "From a")]));
  tellEvents("b", numbered([say("1", "From b")]));
  expect(texts()).toEqual(["From a"]);

  daemon.open("b");
  expect(shell.sent.slice(-2).map(({ request }) => request.type)).toEqual([
    "close_session",
    "open_session",
  ]);
  tellEvents("a", numbered([say("2", "Too late")], 1));
  expect(texts()).toEqual([]);
  daemon.open(null);
  expect(daemon.snapshot().chat).toBeNull();
  expect(shell.sent.at(-1)?.request.type).toBe("close_session");
});

test("after a reconnect, the open chat goes on where it stopped", async () => {
  await connected();
  daemon.open("a");
  const half = agent({ type: "text_delta", data: { item: "2", text: "Tw" } });
  tellEvents("a", numbered([say("1", "One"), half]));
  expect(texts()).toEqual(["One", "Tw"]);

  vi.setSystemTime(Date.now() + 60_000);
  shell.tell({ type: "closed" });
  await vi.waitFor(() => expect(shell.sent.at(-1)?.request.type).toBe("watch_sessions"));
  shell.answer(EMPTY);
  await vi.waitFor(() =>
    expect(shell.sent.at(-1)?.request).toEqual({
      type: "open_session",
      data: { session: "a", after: 1 },
    }),
  );
  tellEvents("a", numbered([say("2", "Two")], 1));
  expect(texts()).toEqual(["One", "Two"]);
});

test("a chat that cannot be loaded says why", async () => {
  await connected();
  daemon.open("a");
  const id = shell.sent.at(-1)?.id ?? 0;
  const error = { code: "failed" as const, message: "There is no such session." };
  shell.tell({ type: "message", data: { type: "refused", data: { id, error } } });
  await vi.waitFor(() => expect(daemon.snapshot().chat?.problem).toBe("There is no such session."));
});

test("a session that finishes elsewhere has a new reply until it is opened", async () => {
  const working = session({ id: "a", state: { type: "working" } });
  await connected({ type: "overview", data: { sessions: [working], usage: [], models: [] } });
  const idle = { ...working, state: { type: "idle" as const } };
  shell.tell({ type: "message", data: { type: "session", data: idle } });
  expect([...daemon.snapshot().unread]).toEqual(["a"]);
  daemon.open("a");
  expect([...daemon.snapshot().unread]).toEqual([]);
});

test("many pieces of a reply are drawn together", async () => {
  await connected();
  daemon.open("a");
  const heard: unknown[] = [];
  daemon.subscribe(() => heard.push(texts()));
  for (const text of ["One", " two", " three"]) {
    tellEvents("a", numbered([agent({ type: "text_delta", data: { item: "1", text } })]));
  }
  expect(texts()).toEqual(["One two three"]);
  expect(heard).toEqual([]);
  expect(frames).toHaveLength(1);
  frames.pop()?.();
  expect(heard).toEqual([["One two three"]]);
  tellEvents("a", numbered([say("1", "One two three.")]));
  expect(frames).toHaveLength(1);
});

test("late events of the session that was open before are ignored", async () => {
  await connected();
  daemon.open("a");
  tellEvents("a", numbered([say("1", "One")]));
  daemon.open("b");
  tellEvents("a", numbered([say("1", "One")]));
  expect(texts()).toEqual([]);
});

test("the models of one agent do not replace those of another", async () => {
  const opus = { id: "opus", name: "Opus", description: "" };
  const claude = { agent: "claude" as const, models: [opus] };
  const codex = { agent: "codex" as const, models: [] };
  await connected({ type: "overview", data: { sessions: [], usage: [], models: [claude] } });
  shell.tell({ type: "message", data: { type: "models", data: codex } });
  expect(daemon.snapshot().models).toEqual([claude, codex]);
  const changed = { ...claude, models: [] };
  shell.tell({ type: "message", data: { type: "models", data: changed } });
  expect(daemon.snapshot().models).toEqual([codex, changed]);
});

test("ending the daemon on purpose does not start a new one", async () => {
  await connected();
  vi.setSystemTime(Date.now() + 60_000);
  const ending = daemon.end();
  const data = { force: true, keep_terminals: false };
  expect(shell.sent.at(-1)?.request).toEqual({ type: "shutdown", data });
  // It can be gone before its answer arrives.
  shell.tell({ type: "closed" });
  await ending;
  expect(shell.connections).toHaveLength(1);
});
