import type { Terminal } from "@xterm/xterm";
import { expect, test } from "vitest";
import type { Screen } from "../daemon/api";
import { connect, createTerminal, onTyped } from "./emulator";
import type { TerminalInput, TerminalUpdate } from "./link";

const SCREEN: Screen = { size: { columns: 80, rows: 24 }, colors: null };

const output = (text: string): TerminalUpdate => ({
  type: "output",
  data: new TextEncoder().encode(text),
});
const size = (columns: number, rows: number): TerminalUpdate => ({
  type: "size",
  data: { columns, rows },
});

/** Connects a terminal to a program that this test plays. */
function open(terminal: Terminal) {
  const sent: TerminalInput[] = [];
  const closed: (string | null)[] = [];
  let tell = (_: TerminalUpdate) => {};
  const terminals = {
    openTerminal(_session: string, _screen: Screen, onUpdate: typeof tell) {
      tell = onUpdate;
      return { send: (input: TerminalInput) => sent.push(input), close() {} };
    },
    copy() {},
  };
  connect(terminal, terminals, "a", SCREEN, (reason) => closed.push(reason));
  return { sent, closed, tell: (...updates: TerminalUpdate[]) => updates.forEach(tell) };
}

/** Waits until everything that was written is shown. */
const shown = (terminal: Terminal) => new Promise<void>((done) => terminal.write("", done));

function lines(terminal: Terminal): string[] {
  const { active } = terminal.buffer;
  const all = Array.from({ length: active.length }, (_, line) =>
    active.getLine(line)?.translateToString(true),
  );
  return all.filter((line) => line !== undefined && line !== "") as string[];
}

test("only what the user types is sent, and no answers to the program", async () => {
  const terminal = createTerminal();
  const typed: string[] = [];
  onTyped(terminal, (text) => typed.push(text));
  const answered: string[] = [];
  terminal.onData((text) => answered.push(text));
  // What terminals are asked: their kind, the cursor, modes, the size, the style and the colors.
  const questions = ["[c", "[>c", "[5n", "[6n", "[?6n", "[?2026$p", "[4$p", "P$qm\x1b\\"];
  terminal.write(questions.map((question) => `\x1b${question}`).join(""));
  await shown(terminal);
  expect(answered.length).toBeGreaterThan(5);
  expect(typed).toEqual([]);

  terminal.input("é\r");
  terminal.write("\x1b[c");
  await shown(terminal);
  terminal.input("a");
  expect(typed).toEqual(["é\r", "a"]);
});

test("output is confirmed once it is shown", async () => {
  const terminal = createTerminal();
  const { sent, tell } = open(terminal);
  tell(output("héllo"), output(" world"));
  expect(sent).toEqual([]);
  await shown(terminal);
  expect(sent).toEqual([
    { type: "shown", data: 6 },
    { type: "shown", data: 6 },
  ]);
  expect(lines(terminal)).toEqual(["héllo world"]);
});

test("a new size does not apply to output that came before it", async () => {
  const terminal = createTerminal();
  const { tell } = open(terminal);
  // With 10 columns, the second X would be in the last one.
  tell(size(20, 5), output("X\x1b[1;15HX\r\n"), size(10, 5), output("Y"));
  await shown(terminal);
  expect(lines(terminal)).toEqual(["X", "    X", "Y"]);
});

test("a new connection replaces the picture and the history once it has something to show", async () => {
  const terminal = createTerminal();
  const first = open(terminal);
  first.tell(output("line\r\n".repeat(40)), { type: "lost", data: "gone" });
  await shown(terminal);
  expect(first.closed).toEqual(["gone"]);

  const second = open(terminal);
  await shown(terminal);
  expect(lines(terminal)).toHaveLength(40);
  second.tell(size(80, 24), output("again"));
  await shown(terminal);
  expect(lines(terminal)).toEqual(["again"]);

  // The program has ended in the meantime, so there is nothing new.
  const third = open(terminal);
  third.tell({ type: "ended" });
  await shown(terminal);
  expect(third.closed).toEqual([null]);
  expect(lines(terminal)).toEqual(["again"]);
});
