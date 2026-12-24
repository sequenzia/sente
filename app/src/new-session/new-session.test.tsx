import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import type { AgentModels, SessionInfo } from "../daemon/api";
import { session, text } from "../testing";
import { NewSession } from "./new-session";

const OPUS = { id: "opus", name: "Opus 5.6", description: "For complex work" };

const markup = (sessions: SessionInfo[], models: AgentModels[] = []) =>
  renderToStaticMarkup(
    <NewSession
      sessions={sessions}
      models={models}
      open={undefined}
      screen={() => ({ size: { columns: 100, rows: 30 }, colors: null })}
      request={() => new Promise(() => {})}
      onStarted={() => {}}
      onClose={() => {}}
    />,
  );

/** The text beside every radio button that is on. */
const chosen = (html: string) =>
  [...html.matchAll(/<input[^>]*type="radio"[^>]*>/g)]
    .filter(([input]) => input.includes("checked"))
    .map(({ index, 0: input }) =>
      text(html.slice(index + input.length).split("</label>")[0] ?? ""),
    );

test("the newest session's choices are suggested", () => {
  const html = markup([session({ agent: "codex", mode: "plan" })]);
  expect(chosen(html)).toEqual([
    "ferry /code/ferry",
    "In the folder itself You see every change right away",
    "Codex",
    "Chat",
    "Plan only The agent makes a plan and changes nothing",
  ]);
});

test("without any session, the user looks for a folder first", () => {
  const html = markup([]);
  expect(html).toContain('value="~/"');
  expect(text(html)).toContain("Choose a folder to work in.");
  expect(text(html)).not.toContain("Choose a recent repository");
});

test("nothing can be started before the folder is known", () => {
  expect(markup([session()])).toMatch(/<button type="submit" aria-disabled="true"/);
});

test("an agent's models have names, and one that never ran says why it has none", () => {
  const models = [{ agent: "claude" as const, models: [OPUS] }];
  const known = markup([session({ model: "opus" })], models);
  expect(known).toMatch(/<option value="opus" selected="">Opus 5.6<\/option>/);
  expect(text(known)).toContain("For complex work");
  const unknown = text(markup([session({ agent: "codex" })], models));
  expect(unknown).toContain("Codex lists its models here once it has run");
});
