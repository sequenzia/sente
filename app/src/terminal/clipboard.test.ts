import { expect, test } from "vitest";
import { copyInProgram, harmless, onCopied } from "./clipboard";
import { createTerminal, onTyped } from "./emulator";

test("a pasted text cannot press keys", () => {
  expect(harmless("a\tb\r\nc\n", true)).toBe("a\tb\r\nc\n");
  expect(harmless("ls\x1b[201~\rrm\x03\x7f\u009b201~ é👩🏽‍💻", true)).toBe(
    "ls[201~\rrm201~ é👩🏽‍💻",
  );
  expect(harmless("one\r\n\ntwo\rthree\n", false)).toBe("one two three ");
});

test("Command+C reaches only a program that has asked for such keys", async () => {
  const terminal = createTerminal();
  const copy = copyInProgram(terminal);
  const typed: string[] = [];
  onTyped(terminal, (text) => typed.push(text));
  const takesIt = async (output: string) => {
    await new Promise<void>((done) => terminal.write(output, done));
    return copy();
  };
  expect(await takesIt("")).toBe(false);
  expect(await takesIt("\x1b[>5u")).toBe(true);
  // An editor starts and ends.
  expect(await takesIt("\x1b[<u")).toBe(false);
  expect(await takesIt("\x1b[>5u")).toBe(true);
  expect(await takesIt("\x1b[>0u")).toBe(false);
  expect(await takesIt("\x1b[<1u")).toBe(true);
  expect(await takesIt("\x1b[=1;3u")).toBe(false);
  expect(await takesIt("\x1b[=1;2u")).toBe(true);
  // herdr-core says it like this to a window that connects again.
  expect(await takesIt("\x1b[=0;1u")).toBe(false);
  expect(await takesIt("\x1b[=5;1u")).toBe(true);
  expect(typed).toEqual(Array.from({ length: 5 }, () => "\x1b[99;9u"));
});

test("a program can copy, but it never learns what is on the clipboard", async () => {
  const terminal = createTerminal();
  const copied: string[] = [];
  const answers: string[] = [];
  onCopied(terminal, (text) => copied.push(text));
  terminal.onData((text) => answers.push(text));
  const encode = (text: string) => btoa(String.fromCharCode(...new TextEncoder().encode(text)));
  const wishes = [
    `c;${encode("é👩🏽‍💻\nb")}`,
    `;${encode("no target")}`,
    `p;${encode("only selected")}`,
    "c;?",
    "c;",
    "c;not base64!",
    "c",
  ];
  const all = wishes.map((wish) => `\x1b]52;${wish}\x07`).join("");
  await new Promise<void>((done) => terminal.write(all, done));
  expect(copied).toEqual(["é👩🏽‍💻\nb", "no target"]);
  expect(answers).toEqual([]);
});
