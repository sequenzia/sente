import { expect, test } from "vitest";
import { question } from "../testing";
import { collect, EMPTY, isOneClick, pick, write } from "./answers";

const several = question({ id: "s", multiple: true });

test("one click is enough only for a single plain choice", () => {
  expect(isOneClick([question()])).toBe(true);
  expect(isOneClick([several])).toBe(false);
  expect(isOneClick([question(), question({ id: "r" })])).toBe(false);
  expect(isOneClick([question({ choices: [] })])).toBe(false);
});

test("a single choice and an own answer replace each other", () => {
  const red = pick(question(), EMPTY, "Red");
  expect(pick(question(), red, "Blue").chosen).toEqual(["Blue"]);
  const own = write(question(), red, "Green");
  expect(own).toEqual({ chosen: [], own: "Green" });
  expect(pick(question(), own, "Red")).toEqual({ chosen: ["Red"], own: "" });
  // Clearing the field does not bring in an empty answer.
  expect(write(question(), red, " ").chosen).toEqual(["Red"]);
});

test("several choices add up and can be taken back", () => {
  const both = pick(several, pick(several, EMPTY, "Red"), "Blue");
  expect(pick(several, both, "Red").chosen).toEqual(["Blue"]);
  const all = write(several, both, " Green ");
  expect(collect([several], { s: all })).toEqual([
    { question: "s", answers: ["Red", "Blue", "Green"] },
  ]);
});

test("nothing is sent until every question has an answer", () => {
  const questions = [question(), several];
  const red = pick(question(), EMPTY, "Red");
  expect(collect(questions, { q: red })).toBeNull();
  expect(collect(questions, { q: red, s: pick(several, EMPTY, "Blue") })).toHaveLength(2);
  const secret = question({ choices: [], secret: true });
  expect(collect([secret], { q: write(secret, EMPTY, " a b ") })?.[0]?.answers).toEqual([" a b "]);
});
