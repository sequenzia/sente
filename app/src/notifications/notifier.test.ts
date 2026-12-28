import { beforeEach, expect, test, vi } from "vitest";
import type { Reply, SessionInfo, SessionState } from "../daemon/api";
import { Daemon, type Update } from "../daemon/connection";
import { session } from "../testing";
import { type Notifications, Notifier, type Permission } from "./notifier";

/** Stands in for the window and the system, and writes down what appears. */
class TestShell implements Notifications {
  shown: string[] = [];
  answer: Permission = "on";
  /** Set by a test that answers the system's question itself. */
  decide: ((permission: Permission) => void) | null = null;
  asked = 0;
  click: (session: string) => void = () => {};
  #tell: (update: Update) => void = () => {};

  async connect(onUpdate: (update: Update) => void): Promise<void> {
    this.#tell = onUpdate;
  }
  // The daemon in these tests says things by itself, and never answers.
  async send(): Promise<void> {}
  tell(info: SessionInfo): void {
    this.#tell({ type: "message", data: { type: "session", data: info } });
  }
  overview(sessions: SessionInfo[]): void {
    const reply: Reply = { type: "overview", data: { sessions, usage: [], models: [] } };
    this.#tell({ type: "message", data: { type: "reply", data: { id: 0, reply } } });
  }

  async permission(): Promise<Permission> {
    return this.answer;
  }
  async askToNotify(): Promise<Permission> {
    this.asked += 1;
    this.answer = await new Promise((resolve) => {
      this.decide = resolve;
    });
    return this.answer;
  }
  notify({ session, title, text }: { session: string; title: string; text: string }): void {
    this.shown.push(`${session}: ${title}, ${text}`);
  }
  withdraw(session: string): void {
    this.shown.push(`${session}: gone`);
  }
  onNoticeClick(listener: (session: string) => void): void {
    this.click = listener;
  }
  openNotificationSettings(): void {}
  showWaiting(count: number): void {
    this.shown.push(`waiting: ${count}`);
  }
  async show(): Promise<void> {
    this.shown.push("window");
  }
}

const STATES: Record<string, SessionState> = {
  starting: { type: "starting" },
  working: { type: "working" },
  needs_you: { type: "needs_you" },
  idle: { type: "idle" },
  interrupted: { type: "interrupted" },
  failed: { type: "failed", data: { message: "git push --token=1234 failed" } },
  usage_limit: { type: "usage_limit", data: { resets_at: null } },
};

let shell: TestShell;
let daemon: Daemon;
let notifier: Notifier;
let permissions: Permission[];
let hasFocus: boolean;

/** Tells about session `a`, and returns what appeared because of it. */
function becomes(state: keyof typeof STATES, fields: Partial<SessionInfo> = {}): string[] {
  shell.shown = [];
  shell.tell(session({ state: STATES[state], ...fields }));
  return shell.shown;
}

beforeEach(() => {
  shell = new TestShell();
  daemon = new Daemon(shell, (run) => run());
  permissions = [];
  hasFocus = false;
  void daemon.connect();
  notifier = new Notifier(
    daemon,
    shell,
    () => hasFocus,
    (permission) => permissions.push(permission),
  );
  notifier.start();
});

test("it tells once when an agent finishes, fails or stops", () => {
  becomes("working");
  expect(becomes("idle")).toEqual(["a: Fix the timetable, Finished"]);
  expect(becomes("idle", { changed_at: 5 })).toEqual([]);
  expect(becomes("working")).toEqual(["a: gone"]);
  expect(becomes("usage_limit")).toEqual(["a: Fix the timetable, Reached the usage limit"]);
  becomes("working");
  expect(becomes("interrupted")).toEqual(["a: Fix the timetable, Interrupted"]);
  becomes("working");
  // Why it failed could be private.
  expect(becomes("failed")).toEqual(["a: Fix the timetable, Failed"]);
});

test("an agent that needs the user also shows on the app's icon", () => {
  becomes("working");
  expect(becomes("needs_you")).toEqual(["a: Fix the timetable, Needs you", "waiting: 1"]);
  // A second question of the same agent.
  expect(becomes("needs_you", { changed_at: 5 })).toEqual([]);
  shell.shown = [];
  shell.tell(session({ id: "b", state: { type: "needs_you" } }));
  expect(shell.shown).toEqual(["waiting: 2"]);
  // Answered somewhere else.
  expect(becomes("working")).toEqual(["a: gone", "waiting: 1"]);
  // A refusal can end the turn at once.
  becomes("needs_you");
  expect(becomes("idle")).toEqual(["a: Fix the timetable, Finished", "waiting: 1"]);
});

test("what was so before is no news", () => {
  shell.overview([session({ state: { type: "needs_you" } }), session({ id: "b" })]);
  expect(shell.shown).toEqual(["waiting: 1"]);
  // An agent that has only started has finished nothing.
  becomes("starting");
  expect(becomes("idle")).toEqual([]);
});

test("nothing appears about a session that the user is looking at", () => {
  hasFocus = true;
  daemon.open("a");
  becomes("working");
  expect(becomes("idle")).toEqual([]);
  daemon.open("b");
  becomes("working");
  expect(becomes("idle")).toEqual(["a: Fix the timetable, Finished"]);
  // The overview shows all of them.
  shell.shown = [];
  daemon.open(null);
  expect(shell.shown).toEqual(["a: gone"]);
  becomes("working");
  expect(becomes("idle")).toEqual([]);
  // An open session does not count while the user is in another app.
  daemon.open("a");
  hasFocus = false;
  becomes("working");
  expect(becomes("idle")).toEqual(["a: Fix the timetable, Finished"]);
  shell.shown = [];
  hasFocus = true;
  notifier.focused();
  notifier.focused();
  expect(shell.shown).toEqual(["a: gone"]);
});

test("a click opens the session", () => {
  becomes("working");
  becomes("needs_you");
  shell.shown = [];
  shell.click("a");
  expect(daemon.snapshot().chat?.session).toBe("a");
  expect(shell.shown).toEqual(["window"]);
  // Left over from before, for a session that is gone.
  shell.click("x");
  expect(daemon.snapshot().chat?.session).toBe("a");
});

test("a removed session takes its notification with it", () => {
  becomes("working");
  becomes("needs_you");
  shell.shown = [];
  shell.overview([]);
  expect(shell.shown).toEqual(["a: gone", "waiting: 0"]);
});

test("the system asks once an agent is at work, and then hears what is still open", async () => {
  shell.answer = "undecided";
  becomes("idle");
  await Promise.resolve();
  expect(shell.asked).toBe(0);
  becomes("working");
  await vi.waitFor(() => expect(shell.decide).not.toBeNull());
  shell.tell(session({ id: "b", state: { type: "working" } }));
  shell.tell(session({ id: "b", state: { type: "idle" } }));
  shell.tell(session({ id: "b", state: { type: "working" } }));
  becomes("needs_you");
  shell.shown = [];
  shell.decide?.("on");
  await vi.waitFor(() => expect(shell.shown).toEqual(["a: Fix the timetable, Needs you"]));
  expect(permissions.at(-1)).toBe("on");
  expect(shell.asked).toBe(1);
});

test("it notices when the user has changed the system's settings", async () => {
  shell.answer = "off";
  notifier.focused();
  await vi.waitFor(() => expect(permissions.at(-1)).toBe("off"));
  becomes("working");
  await Promise.resolve();
  expect(shell.asked).toBe(0);
  shell.answer = "on";
  notifier.focused();
  await vi.waitFor(() => expect(permissions.at(-1)).toBe("on"));
});
