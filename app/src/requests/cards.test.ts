import { expect, test } from "vitest";
import type { SessionInfo } from "../daemon/api";
import { approval, session } from "../testing";
import { arrange, type Card } from "./cards";

const waiting = (id: string, changed_at: number, ...requests: string[]): SessionInfo =>
  session({
    id,
    changed_at,
    state: { type: "needs_you" },
    waiting: requests.map((request) => approval(request)),
  });

const shown = (cards: Card[]) =>
  cards.map(
    ({ session, request, isOpen }) =>
      `${session.id}${request?.data.request ?? " terminal"}${isOpen ? "" : " closed"}`,
  );

test("whoever has waited longest comes first", () => {
  const cards = arrange([], [waiting("b", 20, "1"), waiting("a", 10, "1", "2")], false);
  expect(shown(cards)).toEqual(["a1", "a2", "b1"]);
});

test("an answered card keeps its place while held, and then goes", () => {
  const a = waiting("a", 10, "1");
  const b = waiting("b", 20, "1");
  const before = arrange([], [a, b], true);
  const working = session({ id: "a", changed_at: 30, state: { type: "working" } });
  const held = arrange(before, [working, b], true);
  expect(shown(held)).toEqual(["a1 closed", "b1"]);
  expect(held[0]?.session).toBe(working);
  expect(shown(arrange(held, [working, b], false))).toEqual(["b1"]);
});

test("new cards never push others aside", () => {
  const b = waiting("b", 20, "1");
  const before = arrange([], [b], false);
  const earlier = waiting("a", 10, "1");
  const next = waiting("b", 40, "1", "2");
  expect(shown(arrange(before, [earlier, next], false))).toEqual(["b1", "a1", "b2"]);
});

test("an agent that waits in its terminal has one card, until it no longer waits", () => {
  const terminal = (type: "needs_you" | "working") =>
    session({ id: "t", interface: "terminal", changed_at: 5, state: { type } });
  const a = waiting("a", 10, "1");
  const before = arrange([], [a, terminal("needs_you")], false);
  expect(shown(before)).toEqual(["t terminal", "a1"]);
  const held = arrange(before, [a, terminal("working")], true);
  expect(shown(held)).toEqual(["t terminal closed", "a1"]);
  expect(shown(arrange(held, [a, terminal("working")], false))).toEqual(["a1"]);
  // It asks again while the pointer is still there.
  expect(shown(arrange(held, [a, terminal("needs_you")], true))).toEqual(["t terminal", "a1"]);
});

test("a card for a session that is gone closes", () => {
  const cards = arrange([], [waiting("a", 10, "1")], false);
  expect(shown(arrange(cards, [], true))).toEqual(["a1 closed"]);
  expect(arrange(cards, [], false)).toEqual([]);
});
