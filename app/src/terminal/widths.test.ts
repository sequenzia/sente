import { expect, test } from "vitest";
import { createTerminal } from "./emulator";

async function cells(text: string): Promise<number> {
  const terminal = createTerminal();
  await new Promise<void>((done) => terminal.write(text, done));
  return terminal.buffer.active.cursorX;
}

test("characters take as many cells as in herdr-core", async () => {
  const widths = {
    plain: "abc",
    accent: "e\u0301",
    wide: "日本",
    emoji: "🌊",
    joined: "👩‍💻",
    family: "👨‍👩‍👧‍👦",
    heart: "❤️",
    textAfterJoined: "👩‍💻a",
    emojiAfterEmoji: "🌊🌊",
  };
  const counted = Object.entries(widths).map(async ([name, text]) => [name, await cells(text)]);
  expect(Object.fromEntries(await Promise.all(counted))).toEqual({
    plain: 3,
    accent: 1,
    wide: 4,
    emoji: 2,
    joined: 2,
    family: 2,
    heart: 2,
    textAfterJoined: 3,
    emojiAfterEmoji: 4,
  });
});
