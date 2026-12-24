import { expect, test } from "vitest";
import type { FolderInfo } from "../daemon/api";
import { session } from "../testing";
import {
  type Choices,
  lastModel,
  modelsOf,
  recentProjects,
  suggest,
  toRequest,
  usesWorktree,
} from "./choices";

const place = (path: string, host = "local") => ({ host, path });

const older = session({ id: "a", agent: "codex", mode: "ask", model: "luna", created_at: 1 });
const newer = session({
  id: "b",
  agent: "claude",
  mode: "plan",
  model: "opus",
  project: place("/code/harbor"),
  created_at: 2,
  // Something happened in the older one since, but that is not what the user chose last.
  changed_at: 0,
});

const folder = (fields: Partial<FolderInfo> = {}): FolderInfo => ({
  folder: place("/code/ferry/web"),
  project: place("/code/ferry"),
  is_repository: true,
  trusted: true,
  busy: false,
  ...fields,
});

const choices = (fields: Partial<Choices> = {}): Choices => ({
  agent: "claude",
  mode: "ask",
  model: null,
  inWorktree: null,
  worktreeName: "",
  inTerminal: false,
  ...fields,
});

test("a new session is like the one that is open, or else the newest", () => {
  expect(suggest([older, newer], undefined)).toMatchObject({ agent: "claude", mode: "plan" });
  expect(suggest([older, newer], older)).toMatchObject({ agent: "codex", model: "luna" });
  expect(suggest([], undefined)).toMatchObject({ agent: "claude", mode: "auto", model: null });
});

test("each agent keeps the model it was last used with", () => {
  expect(lastModel([older, newer], "codex")).toBe("luna");
  expect(lastModel([newer], "codex")).toBeNull();
});

test("recent projects are listed once, with that of the open session first", () => {
  const again = session({ id: "c", created_at: 3, project: place("/code/harbor") });
  const elsewhere = session({ id: "d", created_at: 0, project: place("/code/harbor", "server") });
  const sessions = [older, newer, again, elsewhere];
  const ferry = place("/code/ferry");
  const harbor = place("/code/harbor");
  expect(recentProjects(sessions, undefined)).toEqual([harbor, ferry, elsewhere.project]);
  expect(recentProjects(sessions, older)).toEqual([ferry, harbor, elsewhere.project]);
});

test("a chosen model stays in the list when the agent no longer offers it", () => {
  const opus = { id: "opus", name: "Opus 5.6", description: "" };
  const models = [{ agent: "claude" as const, models: [opus] }];
  expect(modelsOf(models, "claude", "opus")).toEqual([opus]);
  expect(modelsOf(models, "claude", null)).toEqual([opus]);
  expect(modelsOf(models, "claude", "old").map(({ id }) => id)).toEqual(["opus", "old"]);
  expect(modelsOf(models, "codex", null)).toEqual([]);
});

test("a busy folder leads to a worktree, unless the user decides otherwise", () => {
  expect(usesWorktree(choices(), folder())).toBe(false);
  expect(usesWorktree(choices(), folder({ busy: true }))).toBe(true);
  expect(usesWorktree(choices({ inWorktree: false }), folder({ busy: true }))).toBe(false);
  expect(usesWorktree(choices({ inWorktree: true }), folder())).toBe(true);
  // The choice was made for another folder, and there is no worktree outside Git.
  expect(usesWorktree(choices({ inWorktree: true }), folder({ is_repository: false }))).toBe(false);
});

const SCREEN = { size: { columns: 100, rows: 30 }, colors: null };

test("the request says what was chosen", () => {
  const request = toRequest(choices({ model: "opus" }), folder(), () => SCREEN);
  expect(request).toEqual({
    type: "start_session",
    data: {
      agent: "claude",
      mode: "ask",
      model: "opus",
      effort: null,
      folder: place("/code/ferry/web"),
      workspace: { type: "folder" },
      terminal: null,
    },
  });
  const workspace = (worktreeName: string) =>
    toRequest(choices({ inWorktree: true, worktreeName }), folder(), () => SCREEN);
  const named = (name: string | null) => ({
    data: { workspace: { type: "new_worktree", data: { name } } },
  });
  expect(workspace(" retry ")).toMatchObject(named("retry"));
  expect(workspace(" ")).toMatchObject(named(null));
});

test("a session starts as a chat, unless the user chooses a terminal", () => {
  const before = session({ interface: "terminal" });
  expect(suggest([before], before).inTerminal).toBe(false);
  const request = toRequest(choices({ inTerminal: true }), folder(), () => SCREEN);
  expect(request).toMatchObject({ data: { terminal: SCREEN } });
});
