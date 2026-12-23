import { expect, test } from "vitest";
import {
  age,
  detail,
  inOrder,
  place,
  repository,
  resetTime,
  title,
  withNewReplies,
} from "./sessions";
import { session } from "./testing";

test("problems come first, and running sessions do not move when they change", () => {
  const sessions = [
    session({ id: "idle", changed_at: 90 }),
    session({ id: "unread", changed_at: 10 }),
    session({ id: "older", state: { type: "working" }, created_at: 1, changed_at: 80 }),
    session({ id: "newer", state: { type: "working" }, created_at: 2, changed_at: 70 }),
    session({ id: "failed", state: { type: "failed", data: { message: "no" } }, changed_at: 5 }),
    session({ id: "cut off", state: { type: "interrupted" }, changed_at: 6 }),
  ];
  const order = inOrder(sessions, new Set(["unread"])).map(({ id }) => id);
  expect(order).toEqual(["failed", "cut off", "newer", "older", "unread", "idle"]);
});

test("a reply is new if its turn ended while the session was not open", () => {
  const none: ReadonlySet<string> = new Set();
  const idle = session({ id: "a" });
  const working = session({ id: "a", state: { type: "working" } });
  const failed = session({ id: "a", state: { type: "failed", data: { message: "no" } } });
  const unread = withNewReplies(none, [working], [idle], undefined);
  expect([...unread]).toEqual(["a"]);
  expect([...withNewReplies(none, [working], [idle], "a")]).toEqual([]);
  // Sessions that were already idle when the app started say nothing new.
  expect([...withNewReplies(none, [], [idle], undefined)]).toEqual([]);
  expect([...withNewReplies(none, [working], [failed], undefined)]).toEqual([]);

  expect(withNewReplies(unread, [idle], [idle], undefined)).toBe(unread);
  expect([...withNewReplies(unread, [idle], [working], undefined)]).toEqual([]);
});

test("the place says which copy of the repository it is", () => {
  const at = (path: string) => session({ folder: { host: "local", path } });
  expect(repository(session())).toBe("ferry");
  expect(place(session())).toBe("main folder");
  expect(place(at("/code/ferry/packages/api"))).toBe("packages/api");
  expect(place(at("/code/ferry-hotfix"))).toBe("ferry-hotfix");
  const worktree = { name: "times", branch: "sente/times", removed: false };
  expect(place(session({ worktree }))).toBe("sente/times");
  expect(place(session({ worktree: { ...worktree, removed: true } }))).toContain("removed");
});

test("the detail matches the state", () => {
  const failed = { type: "failed" as const, data: { message: "\nno network\nat line 3" } };
  expect(detail(session({ state: failed, detail: "old" }))).toBe("no network");
  expect(detail(session({ state: { type: "working" }, detail: "cargo test" }))).toBe("cargo test");
  expect(detail(session({ background: ["pnpm dev"] }))).toBe("Still running: pnpm dev");
  expect(detail(session())).toBeNull();
  expect(title(session({ title: null }))).toBe("New session");
});

test("times are short", () => {
  const minute = 60_000;
  const ages = [0, 59_999, minute, 59 * minute, 60 * minute, 47 * 60 * minute];
  expect(ages.map((ago) => age(1e12, 1e12 + ago))).toEqual([
    "now",
    "now",
    "1 min",
    "59 min",
    "1 h",
    "1 d",
  ]);
  // The clocks of two machines can differ a little.
  expect(age(1e12 + minute, 1e12)).toBe("now");
  const noon = new Date(2026, 0, 5, 12).getTime();
  expect(resetTime(noon / 1000 + 60, noon)).toMatch(/^at /);
  expect(resetTime(noon / 1000 + 86_400, noon)).toMatch(/^on \p{L}+/u);
});
