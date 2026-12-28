import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import { add, EMPTY } from "./chat/log";
import type { Entry, SessionInfo } from "./daemon/api";
import { SessionView } from "./session-view";
import { numbered, session, text } from "./testing";

const HELLO: Entry = {
  type: "prompt",
  data: { text: "Hello", from: { client: "app", acts_for: "person" } },
};

const MOVED: Entry = {
  type: "terminal_started",
  data: { from: { client: "app", acts_for: "person" } },
};

const view = (fields: Partial<SessionInfo>, ...entries: Entry[]) =>
  renderToStaticMarkup(
    <SessionView
      session={session(fields)}
      chat={{ session: "a", log: add(EMPTY, numbered(entries)), problem: null }}
      drafts={new Map()}
      commitDrafts={new Map()}
      terminals={{ openTerminal: () => ({ send() {}, close() {} }), copy() {} }}
      isConnected
      screen={() => ({ size: { columns: 100, rows: 30 }, colors: null })}
      request={() => new Promise(() => {})}
    />,
  );

/** The names of the views, with the one that is shown in brackets. */
const views = (html: string) =>
  [...html.matchAll(/<button[^>]* aria-pressed="(true|false)"[^>]*>(.*?)<\/button>/g)].map(
    ([, isShown, name = ""]) => (isShown === "true" ? `[${text(name)}]` : text(name)),
  );

test("a chat can be moved to the terminal, and shows its messages", () => {
  const html = view({}, HELLO);
  expect(views(html)).toEqual(["[Chat]", "Changes"]);
  expect(text(html)).toContain("Open in terminal Hello");
});

test("a chat without its worktree cannot move any more", () => {
  const worktree = { name: "a", branch: "sente/a", removed: true };
  expect(view({ worktree })).toMatch(/aria-disabled="true"[^>]*>Open in terminal/);
});

test("the chat from before the terminal can be read, if there was one", () => {
  const terminal = { interface: "terminal" } as const;
  expect(views(view(terminal, HELLO))).toEqual(["[Terminal]", "Chat", "Changes"]);
  expect(views(view(terminal, MOVED))).toEqual(["[Terminal]", "Changes"]);
  expect(text(view(terminal, HELLO))).not.toContain("Open in terminal");
});
