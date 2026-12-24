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
    newEmoji: "🫠",
    hexagram: "䷀",
    skinTone: "👍🏽",
    skinToneOfNarrow: "✌🏽",
    skinToneOfWave: "🌊🏽",
    joinedSkinTones: "👩🏻‍🤝‍👨🏿",
    flags: "🇫🇷🇯🇵",
    halfAFlag: "🇫a",
    key: "1️⃣",
    notAnEmoji: "a\ufe0fb",
    joinedLetters: "a\u200db",
    letterBeforeEmoji: "a\u200d🌊",
    letterAfterEmoji: "🌊\u200da",
    twoJoiners: "👩\u200d\u200d👩",
    accentAfterColor: "e\x1b[31m\u0301x",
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
    newEmoji: 2,
    hexagram: 2,
    skinTone: 2,
    skinToneOfNarrow: 1,
    skinToneOfWave: 4,
    joinedSkinTones: 2,
    flags: 4,
    halfAFlag: 3,
    key: 2,
    notAnEmoji: 2,
    joinedLetters: 2,
    letterBeforeEmoji: 3,
    letterAfterEmoji: 3,
    twoJoiners: 4,
    accentAfterColor: 2,
  });
});
