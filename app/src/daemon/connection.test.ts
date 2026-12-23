import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { session } from "../testing";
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

const EMPTY: Reply = { type: "overview", data: { sessions: [], usage: [] } };

let shell: TestShell;
let daemon: Daemon;

async function connected(overview = EMPTY): Promise<void> {
  const connecting = daemon.connect();
  await vi.waitFor(() => expect(shell.sent.at(-1)?.request.type).toBe("watch_sessions"));
  shell.answer(overview);
  await connecting;
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  shell = new TestShell();
  daemon = new Daemon(shell);
});

afterEach(() => {
  vi.useRealTimers();
});

test("changes replace what the overview said", async () => {
  const old = session({ id: "a", state: { type: "working" } });
  await connected({ type: "overview", data: { sessions: [old, session({ id: "b" })], usage: [] } });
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
  await connected({ type: "overview", data: { sessions: [session({ id: "a" })], usage: [] } });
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
