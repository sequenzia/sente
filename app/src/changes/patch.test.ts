import { expect, test } from "vitest";
import { readPatch, visible } from "./patch";

/** One text for each line: its two numbers, its sign and its content. */
const lines = (patch: string) =>
  readPatch(patch).flatMap(({ lines }) =>
    lines.map(({ type, before, after, text, isCutOff }) => {
      const sign = { same: "=", added: "+", removed: "-" }[type];
      return `${before ?? ""}|${after ?? ""}|${sign}${text}${isCutOff ? "|end" : ""}`;
    }),
  );

test("lines get the numbers they have before and after the change", () => {
  const patch = [
    "@@ -3,3 +3,4 @@ fn main() {",
    " a",
    "-b",
    "+B",
    "+c",
    " d",
    "@@ -20 +21 @@",
    "-x",
    "+y",
    "",
  ].join("\n");
  expect(lines(patch)).toEqual(["3|3|=a", "4||-b", "|4|+B", "|5|+c", "5|6|=d", "20||-x", "|21|+y"]);
  expect(readPatch(patch).map(({ skipped, near }) => [skipped, near])).toEqual([
    [2, "fn main() {"],
    [14, ""],
  ]);
});

test("a new file starts at 1, and so does one that was deleted", () => {
  expect(lines("@@ -0,0 +1,2 @@\n+a\n+b\n")).toEqual(["|1|+a", "|2|+b"]);
  expect(lines("@@ -1,2 +0,0 @@\n-a\n-b\n")).toEqual(["1||-a", "2||-b"]);
  expect(readPatch("@@ -0,0 +1 @@\n+a\n")[0]?.skipped).toBe(0);
});

test("lines that were only added are after the line that Git names", () => {
  expect(lines("@@ -5,0 +6,2 @@\n+a\n+b\n@@ -9 +11 @@\n-c\n+d\n")).toEqual([
    "|6|+a",
    "|7|+b",
    "9||-c",
    "|11|+d",
  ]);
  const skipped = readPatch("@@ -5,0 +6,2 @@\n+a\n+b\n@@ -9 +11 @@\n-c\n+d\n");
  expect(skipped.map((part) => part.skipped)).toEqual([5, 3]);
});

test("content that looks like Git's own format is content", () => {
  expect(lines("@@ -1,3 +1,2 @@\n---- a\n-\\ b\n+@@ -1 +1 @@\n \n")).toEqual([
    "1||---- a",
    "2||-\\ b",
    "|1|+@@ -1 +1 @@",
    "3|2|=",
  ]);
});

test("a missing line break at the end is noticed", () => {
  const patch = "@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+a\n";
  expect(lines(patch)).toEqual(["1||-a|end", "|1|+a"]);
});

test("line ends of Windows are only shown if they have changed", () => {
  expect(lines("@@ -1,2 +1,2 @@\n a\r\n-b\r\n+c\r\n")).toEqual(["1|1|=a", "2||-b", "|2|+c"]);
  expect(lines("@@ -1 +1 @@\n-a\r\n+a\n")).toEqual(["1||-a\\r", "|1|+a"]);
});

test("nothing can hide in a line, or turn it around", () => {
  expect(visible("if (a\u202e) { \u2066// b\u0000\u001b[2J")).toBe(
    "if (a\\u{202e}) { \\u{2066}// b\\u{0}\\u{1b}[2J",
  );
  expect(visible("\tä 日本 👩‍🚀 שלום")).toBe("\tä 日本 👩‍🚀 שלום");
  expect(visible("deep/line\nbreak.txt")).toBe("deep/line\\nbreak.txt");
  expect(readPatch("@@ -1 +1 @@ f\u202e\n-a\n+b\n")[0]?.near).toBe("f\\u{202e}");
});

test("the same content gives no parts", () => {
  expect(readPatch("")).toEqual([]);
});
