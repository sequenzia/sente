import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, expect, test } from "vitest";
import type { SessionInfo } from "../daemon/api";
import type { Daemon, Status } from "../daemon/connection";
import { session, text } from "../testing";
import { QuitDialog } from "./quit";
import { listen, type Quitting } from "./quitting";

const working = session({ id: "a", state: { type: "working" } });
const waiting = session({ id: "b", state: { type: "needs_you" }, title: "Retry webhooks" });
const serving = session({ id: "c", background: ["pnpm dev"], title: "Try the page" });
const idle = session({ id: "d" });

let did: string[];

/** Stands in for the window, and notes what it was told. */
class TestWindow implements Quitting {
  chooseQuit = () => {};

  onQuit(listener: () => void): void {
    this.chooseQuit = listener;
  }

  async show(): Promise<void> {
    did.push("show");
  }

  async quit(): Promise<void> {
    did.push("quit");
  }
}

beforeEach(() => {
  did = [];
});

function chooseQuit(sessions: SessionInfo[], status: Status = { type: "connected" }): void {
  const daemon = { snapshot: () => ({ status, sessions }) } as unknown as Daemon;
  const window = new TestWindow();
  listen(daemon, window, (sessions) => did.push(`ask about ${sessions}`));
  window.chooseQuit();
}

test("quitting asks about every agent that would be cut off", () => {
  chooseQuit([working, waiting, serving, idle]);
  expect(did).toEqual(["ask about a,b,c", "show"]);
});

test("quitting asks nothing when no agent is at work", () => {
  chooseQuit([idle, session({ id: "e", state: { type: "interrupted" } })]);
  expect(did).toEqual(["quit"]);
});

test("without a connection, quitting still works", () => {
  chooseQuit([working], { type: "failed", message: "Lost." });
  chooseQuit([working], { type: "connecting" });
  expect(did).toEqual(["quit", "quit"]);
});

const markup = (sessions: SessionInfo[], idleTerminals = 0) =>
  renderToStaticMarkup(
    <QuitDialog
      sessions={sessions}
      idleTerminals={idleTerminals}
      onKeep={() => {}}
      onStop={() => {}}
      onCancel={() => {}}
    />,
  );

test("the question says what each agent is doing", () => {
  const html = text(markup([working, waiting, serving]));
  expect(html).toContain("These agents are still at work:");
  expect(html).toContain("Fix the timetable ferry, working");
  expect(html).toContain("Retry webhooks ferry, needs you");
  expect(html).toContain("Try the page ferry, still running: pnpm dev");
  expect(text(markup([working]))).toContain("This agent is still at work:");
});

test("the question says if stopping also closes terminals that are not at work", () => {
  expect(text(markup([working]))).not.toContain("terminal");
  expect(text(markup([working], 1))).toContain("also closes 1 idle terminal, with");
  expect(text(markup([working], 2))).toContain("also closes 2 idle terminals, with");
});

test("Enter keeps the agents running", () => {
  const submits = markup([working]).match(/<button type="submit".*?<\/button>/g) ?? [];
  expect(submits.map(text)).toEqual(["Keep running and quit"]);
});
