import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import type { Entry, SessionInfo } from "../daemon/api";
import { agent, approval, numbered, session, text } from "../testing";
import { Chat } from "./chat";
import { add, EMPTY } from "./log";
import { MoveDialog } from "./move-dialog";

const markup = (info: SessionInfo, ...entries: Entry[]) =>
  renderToStaticMarkup(
    <Chat
      session={info}
      chat={{ session: info.id, log: add(EMPTY, numbered(entries)), problem: null }}
      drafts={new Map([["a", "Half a message"]])}
      screen={() => ({ size: { columns: 100, rows: 30 }, colors: null })}
      request={() => new Promise(() => {})}
      onTerminal={() => {}}
    />,
  );

const reply = (text: string) =>
  markup(session(), agent({ type: "text", data: { item: "1", text } }));
const tool = (name: string, summary: string) =>
  agent({ type: "tool_started", data: { id: "1", name, summary } });

test("links open web pages only, and images are not loaded", () => {
  const html = reply(
    [
      "[docs](https://example.com/docs)",
      "[file](/code/ferry/src/app.ts)",
      "[bad](javascript:alert(1))",
      "![chart](https://example.com/chart.png)",
    ].join(" "),
  );
  const addresses = [...html.matchAll(/href="([^"]*)"/g)].map(([, address]) => address);
  expect(addresses).toEqual(["https://example.com/docs", "https://example.com/chart.png"]);
  expect(html).not.toContain("<img");
  expect(text(html)).toContain("docs file bad chart");
});

test("HTML in a reply is shown and not used", () => {
  const html = reply("Add <button onclick=x>Go</button> here");
  expect(html).not.toContain("<button onclick");
  expect(text(html)).toContain("Add <button onclick=x>Go</button> here");
});

test("line breaks stay where the agent wrote them", () => {
  const breaks = (markdown: string) => reply(markdown).match(/<br\/>/g)?.length ?? 0;
  expect(reply("one\ntwo **three\nfour**")).toMatch(/one<br\/>\s*two <strong>three<br\/>\s*four/);
  expect(breaks("- one\n  two\n- three\n  - four")).toBe(1);
  expect(breaks("one  \ntwo")).toBe(1);
  expect(breaks("one\n\ntwo\n\n```\na\nb\n```\n\n| a |\n|---|\n| b |")).toBe(0);
});

test("tables are shown as tables", () => {
  expect(reply("| a | b |\n|---|---|\n| 1 | 2 |")).toContain("<td>1</td>");
});

test("paths are shown without the session's folder, and commands as they are", () => {
  const shown = (summary: string) => text(markup(session(), tool("Edit", summary)));
  expect(shown("/code/ferry/src/a.ts, /code/ferry/b.ts")).toContain("Edit src/a.ts, b.ts Running");
  expect(shown("cat /code/ferry/b.ts")).toContain("cat /code/ferry/b.ts");
  expect(shown("/code/ferry-api/b.ts")).toContain("/code/ferry-api/b.ts");
});

test("a tool without a description has its name only once", () => {
  expect(text(markup(session(), tool("Compact", "Compact"))).match(/Compact/g)).toHaveLength(1);
});

test("while the agent waits for an answer, its tools wait too", () => {
  const waiting = session({ state: { type: "needs_you" }, waiting: [approval("1")] });
  const shown = text(markup(waiting, agent({ type: "turn_started" }), tool("Bash", "git push")));
  expect(shown).toContain("git push Waiting");
  expect(shown).toContain("Claude needs your approval");
  expect(shown).toMatch(/Stop$/);
});

test("a message can be sent while a question is open, if no turn is running", () => {
  const waiting = session({ state: { type: "needs_you" }, waiting: [approval("1")] });
  expect(text(markup(waiting))).toMatch(/Send$/);
  expect(text(markup(session({ state: { type: "working" } })))).toMatch(/Stop$/);
});

test("a message that was not sent yet is still there", () => {
  expect(markup(session())).toContain("Half a message");
});

test("an action that the agent's reviewer blocked is not shown as denied by the user", () => {
  const review = { tool: "1", allowed: false, reason: "Pushes are not allowed" };
  const finished = { id: "1", outcome: "denied" as const, output: "" };
  const shown = text(
    markup(
      session(),
      tool("Bash", "git push"),
      agent({ type: "action_reviewed", data: review }),
      agent({ type: "tool_finished", data: finished }),
    ),
  );
  expect(shown).toContain("git push Blocked");
  expect(shown).not.toContain("Denied");
});

test("a session without its worktree takes no more messages", () => {
  const worktree = { name: "a", branch: "sente/a", removed: true };
  const html = markup(session({ worktree }));
  expect(html).toContain("This session has ended");
  expect(html).toMatch(/<textarea[^>]* readOnly=""/);
  expect(markup(session({ worktree: { ...worktree, removed: false } }))).toContain(
    "Message Claude",
  );
});

test("commands that still run in the background can be stopped, but not during a turn", () => {
  const background = ["pnpm dev", "cargo watch"];
  expect(text(markup(session({ background })))).toContain(
    "Still running: pnpm dev, cargo watch Stop all",
  );
  const working = text(markup(session({ background, state: { type: "working" } })));
  expect(working).toContain("Still running: pnpm dev, cargo watch");
  expect(working).not.toContain("Stop all");
});

test("a new session takes its first message while the agent starts, and only one", () => {
  const starting = session({ state: { type: "starting" } });
  const first = markup(starting);
  expect(first).toContain("Message Claude");
  expect(text(first)).toMatch(/Send$/);
  const from = { client: "app", acts_for: "person" as const };
  const sent = markup(starting, { type: "prompt", data: { text: "Hello", from } });
  expect(text(sent)).toMatch(/Stop$/);
});

test("a chat that has moved to the terminal can be read, but takes no messages", () => {
  const html = markup(session({ interface: "terminal" }), {
    type: "prompt",
    data: { text: "Hello", from: { client: "app", acts_for: "person" } },
  });
  expect(text(html)).toContain("Hello");
  expect(text(html)).toContain("Back to the terminal");
  expect(html).not.toContain("<textarea");
  expect(text(markup(session()))).toContain("Open in terminal");
});

test("moving a chat says what it ends", () => {
  const question = (fields: Partial<SessionInfo>, hasDraft = false) =>
    renderToStaticMarkup(
      <MoveDialog
        session={session(fields)}
        hasDraft={hasDraft}
        screen={() => ({ size: { columns: 100, rows: 30 }, colors: null })}
        request={() => new Promise(() => {})}
        onClose={() => {}}
      />,
    );
  const submit = (html: string) =>
    text(/<button type="submit".*?<\/button>/.exec(html)?.[0] ?? "none");

  const idle = question({});
  expect(submit(idle)).toBe("Open in terminal");
  expect(text(idle)).not.toMatch(/stops|stays behind/);
  const working = question({ state: { type: "working" } });
  expect(text(working)).toContain("Claude is still at work. This stops the turn.");
  expect(submit(working)).toBe("Stop and open in terminal");
  const serving = question({ background: ["pnpm dev", "cargo watch"] });
  expect(text(serving)).toContain("This stops what is still running: pnpm dev, cargo watch");
  expect(submit(serving)).toBe("Stop and open in terminal");
  expect(text(question({}, true))).toContain("stays behind");
});
