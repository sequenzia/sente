import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import type { Approval, SessionInfo } from "../daemon/api";
import { PlanUsage } from "../plan-usage";
import { approval, question, session, text } from "../testing";
import { Overview } from "./overview";

const markup = (...sessions: SessionInfo[]) =>
  renderToStaticMarkup(
    <Overview
      sessions={sessions}
      unread={new Set(["unread"])}
      onOpen={() => {}}
      request={() => new Promise(() => {})}
    />,
  );

test("a waiting session is a card and not also a row", () => {
  const waiting = session({
    id: "w",
    title: "Push the tag",
    state: { type: "needs_you" },
    waiting: [approval("1", { reason: "Needs the network" })],
  });
  const shown = text(markup(waiting, session({ title: "Fix the timetable" })));
  expect(shown).toContain("1 session needs you");
  expect(shown).toContain("Needs the network");
  expect(shown.match(/Push the tag/g)).toHaveLength(1);
  expect(shown.match(/Fix the timetable/g)).toHaveLength(1);
});

test("an agent that waits in its terminal says why, and can only be answered there", () => {
  const terminal = session({
    interface: "terminal",
    title: "Push the tag",
    state: { type: "needs_you" },
    detail: "asks for permission",
  });
  const html = markup(terminal, session({ id: "b" }));
  expect(text(html)).toContain("1 session needs you");
  expect(text(html)).toContain("Asks for permission");
  const buttons = [...html.matchAll(/<button[^>]*>(.*?)<\/button>/g)].map(([, name]) => name);
  expect(buttons).toEqual(["Push the tag", "Open terminal", "Fix the timetable"]);
});

test("a stopped agent looks different from one that waits for a message", () => {
  const mark = (fields: Partial<SessionInfo>) =>
    /<td[^>]*><span class="flex[^"]*">(.*?)<\/td>/.exec(markup(session(fields)))?.[1] ?? "";
  expect(text(mark({}))).toBe("Idle");
  expect(text(mark({ agent_running: false }))).toBe("Stopped");
  expect(mark({ agent_running: false }).replace("Stopped", "Idle")).not.toBe(mark({}));
  // It has a state of its own, which matters more.
  const failed = { type: "failed", data: { message: "No network" } } as const;
  expect(text(mark({ agent_running: false, state: failed }))).toBe("Failed");
});

test("a reply that the user has not seen is marked", () => {
  expect(text(markup(session({ id: "unread" })))).toContain("New reply");
  expect(text(markup(session({ id: "seen" })))).not.toContain("New reply");
});

test("the options are the agent's own, in the same order for every agent", () => {
  const options: Approval["options"] = [
    { kind: "allow_and_remember", label: "Allow, and always allow `git push` permanently" },
    { kind: "deny_and_stop", label: "Deny and stop" },
    { kind: "deny", label: "Deny" },
    { kind: "allow_once", label: "Allow once" },
  ];
  const html = markup(
    session({ state: { type: "needs_you" }, waiting: [approval("1", { options })] }),
  );
  const labels = [...html.matchAll(/<button[^>]*>(.*?)<\/button>/g)].map(([, label]) =>
    text(label ?? ""),
  );
  expect(labels).toEqual([
    "Fix the timetable",
    "Allow once",
    "Deny",
    "Deny and stop",
    "Allow, and always allow git push permanently",
  ]);
});

test("a question that is a secret is never shown as plain text", () => {
  const secret = question({ choices: [], secret: true });
  const html = markup(
    session({
      state: { type: "needs_you" },
      waiting: [{ type: "questions", data: { request: "1", questions: [secret] } }],
    }),
  );
  expect(html).toContain('type="password"');
});

test("without sessions, the page says how to start one", () => {
  expect(text(markup())).toContain("sente chat claude");
});

test("usage from before the last reset is left out", () => {
  const now = Date.now() / 1000;
  const window = (name: string, used_percent: number, resets_at: number | null) => ({
    name,
    used_percent,
    resets_at,
  });
  const windows = [
    window("5 hours", 80, now - 60),
    window("7 days", 41.6, now + 60),
    window("30 days", 130, null),
  ];
  const usage = { exhausted: false, windows };
  const shown = text(renderToStaticMarkup(<PlanUsage usage={[{ agent: "codex", usage }]} />));
  expect(shown).toBe("Plan used Codex 7 days 42% Codex 30 days 100%");
});

test("it says so if the system blocks notifications", () => {
  const shown = (onAllow?: () => void) =>
    text(
      renderToStaticMarkup(
        <Overview
          sessions={[session()]}
          unread={new Set()}
          onOpen={() => {}}
          request={() => new Promise(() => {})}
          onAllow={onAllow}
        />,
      ),
    );
  expect(shown(() => {})).toContain("Notifications are off");
  expect(shown()).not.toContain("Notifications");
});
