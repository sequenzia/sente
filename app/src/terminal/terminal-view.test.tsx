import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import type { SessionInfo } from "../daemon/api";
import { session, text } from "../testing";
import { TerminalView } from "./terminal-view";

const view = (fields: Partial<SessionInfo>, isConnected = true, onChat?: () => void) =>
  text(
    renderToStaticMarkup(
      <TerminalView
        session={session({ interface: "terminal", ...fields })}
        terminals={{ openTerminal: () => ({ send() {}, close() {} }), copy() {} }}
        isConnected={isConnected}
        request={() => new Promise(() => {})}
        onChat={onChat}
      />,
    ),
  );

test("an agent that has stopped can be started again", () => {
  expect(view({ agent_running: false })).toContain("Claude isn't running. Start again");
  const failed = { type: "failed", data: { message: "No credit left\nmore" } } as const;
  expect(view({ agent_running: false, state: failed })).toContain("No credit left Start again");
});

test("nothing covers the terminal of an agent that runs or starts", () => {
  expect(view({})).not.toContain("Start again");
  expect(view({ agent_running: false, state: { type: "starting" } })).not.toContain("again");
  // The page already says that there is no connection.
  expect(view({ agent_running: false }, false)).not.toContain("again");
});

test("the chat from before can be read, if there was one", () => {
  expect(view({}, true, () => {})).toContain("Read the chat");
  expect(view({})).not.toContain("Read the chat");
});
