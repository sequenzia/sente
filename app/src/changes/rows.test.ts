import { expect, test } from "vitest";
import { countRows } from "./rows";

test("a line breaks before the word that does not fit", () => {
  expect(countRows("", 10)).toBe(1);
  expect(countRows("0123456789", 10)).toBe(1);
  expect(countRows("0123 56789", 10)).toBe(1);
  expect(countRows("0123 567890", 10)).toBe(2);
  expect(countRows("aaaaaa bbbbbb cccccc", 10)).toBe(3);
});

test("a word that is longer than a row is cut", () => {
  expect(countRows("0123456789a", 10)).toBe(2);
  expect(countRows("ab 0123456789012345678901234", 10)).toBe(4);
  expect(countRows("0123456789012 4567", 10)).toBe(2);
  expect(countRows("0123456789012 45678901", 10)).toBe(3);
});

test("spaces at the end of a row need no new one, and tabs are wide", () => {
  expect(countRows("0123456789    ", 10)).toBe(1);
  expect(countRows("\t\tab", 10)).toBe(1);
  expect(countRows("\t\tabc", 10)).toBe(2);
});
