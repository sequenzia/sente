import { Unicode11Addon } from "@xterm/addon-unicode11";
import type { IUnicodeVersionProvider, Terminal } from "@xterm/xterm";

const JOINER = 0x200d;
const AS_EMOJI = 0xfe0f;

/** First and last characters that take two cells in herdr-core 0.1.23, but not in Unicode 11. */
const WIDE_SINCE_THEN = [
  [0x2630, 0x2637],
  [0x268a, 0x268f],
  [0x2e3a, 0x2e3b],
  [0x2ffc, 0x2fff],
  [0x31bb, 0x31bf],
  [0x31e4, 0x31e5],
  [0x31ef, 0x31ef],
  [0x4dc0, 0x4dff],
  [0x16ff0, 0x16ff6],
  [0x187f8, 0x187ff],
  [0x18af3, 0x18cda],
  [0x18cff, 0x18d20],
  [0x18d80, 0x18df2],
  [0x18e00, 0x19191],
  [0x191a0, 0x191d2],
  [0x1aff0, 0x1aff3],
  [0x1aff5, 0x1affb],
  [0x1affd, 0x1affe],
  [0x1b11f, 0x1b128],
  [0x1b132, 0x1b132],
  [0x1b155, 0x1b155],
  [0x1b168, 0x1b168],
  [0x1d300, 0x1d356],
  [0x1d360, 0x1d376],
  [0x1f1ae, 0x1f1ae],
  [0x1f6d6, 0x1f6d9],
  [0x1f6dc, 0x1f6df],
  [0x1f6fb, 0x1f6fc],
  [0x1f7da, 0x1f7da],
  [0x1f7f0, 0x1f7f0],
  [0x1f90c, 0x1f90c],
  [0x1f972, 0x1f972],
  [0x1f977, 0x1f979],
  [0x1f9a3, 0x1f9a4],
  [0x1f9ab, 0x1f9ad],
  [0x1f9cb, 0x1f9cc],
  [0x1fa74, 0x1fa77],
  [0x1fa7b, 0x1fa7c],
  [0x1fa83, 0x1fa8f],
  [0x1fa96, 0x1fac6],
  [0x1fac8, 0x1fac8],
  [0x1facc, 0x1fadd],
  [0x1fadf, 0x1faeb],
  [0x1faef, 0x1fafa],
] as const;

/** What a character does with the one after it. */
const CAN_BE_EMOJI = 1;
const IS_PICTURE = 2;
const TAKES_SKIN_TONE = 4;
const HAS_JOINER = 8;
const IS_HALF_A_FLAG = 16;

/**
 * Counts characters like herdr-core does, because lines wrap in the wrong place otherwise. An emoji
 * of several characters, such as 👩🏽‍💻 or 🇫🇷, takes as many cells as one.
 */
export function setWidths(terminal: Terminal): void {
  terminal.unicode.register(likeHerdrCore(unicode11()));
  terminal.unicode.activeVersion = "sente";
}

function likeHerdrCore(base: IUnicodeVersionProvider): IUnicodeVersionProvider {
  // Every character on the screen is looked up here. 0 means not seen yet.
  const seen = new Uint8Array(0x20000);
  const lookUp = (code: number): number => {
    const known = seen[code];
    if (known) {
      return known;
    }
    const found = 0x80 | (effectOf(code) << 2) | widthOf(code, base);
    seen[code] = found;
    return found;
  };

  return {
    version: "sente",
    wcwidth: (code) => (lookUp(code) & 3) as 0 | 1 | 2,
    charProperties(code, before) {
      const found = lookUp(code);
      const width = found & 3;
      const effect = (found >> 2) & 31;
      const widthBefore = (before >> 1) & 3;
      const effectBefore = before >> 3;
      const picture = effectBefore & IS_PICTURE;

      if (code === JOINER) {
        const joins = picture && !(effectBefore & HAS_JOINER);
        return joined(widthBefore, joins ? IS_PICTURE | HAS_JOINER : 0);
      }
      if (width === 0) {
        const isWide = code === AS_EMOJI && effectBefore & CAN_BE_EMOJI;
        return joined(isWide ? 2 : widthBefore, picture);
      }
      if (effectBefore & HAS_JOINER && effect & IS_PICTURE) {
        return joined(Math.max(widthBefore, width), effect);
      }
      if (effectBefore & TAKES_SKIN_TONE && isSkinTone(code)) {
        return joined(widthBefore, IS_PICTURE);
      }
      if (effectBefore & effect & IS_HALF_A_FLAG) {
        return joined(2, 0);
      }
      return (effect << 3) | (width << 1);
    },
  };
}

/** xterm.js keeps this as a number: whether it joins the one before, the width, and what is ours. */
function joined(width: number, effect: number): number {
  return (effect << 3) | (width << 1) | 1;
}

function widthOf(code: number, base: IUnicodeVersionProvider): number {
  const isWide =
    isHalfAFlag(code) || WIDE_SINCE_THEN.some(([first, last]) => first <= code && code <= last);
  return isWide ? 2 : base.wcwidth(code);
}

function effectOf(code: number): number {
  const character = String.fromCodePoint(code);
  return (
    (/\p{Emoji}/u.test(character) ? CAN_BE_EMOJI : 0) |
    (/\p{Extended_Pictographic}/u.test(character) ? IS_PICTURE : 0) |
    (/\p{Emoji_Modifier_Base}/u.test(character) ? TAKES_SKIN_TONE : 0) |
    (isHalfAFlag(code) ? IS_HALF_A_FLAG : 0)
  );
}

function isSkinTone(code: number): boolean {
  return code >= 0x1f3fb && code <= 0x1f3ff;
}

function isHalfAFlag(code: number): boolean {
  return code >= 0x1f1e6 && code <= 0x1f1ff;
}

/** The add-on only offers its widths to a terminal. */
function unicode11(): IUnicodeVersionProvider {
  const found: IUnicodeVersionProvider[] = [];
  const unicode = { register: (provider: IUnicodeVersionProvider) => found.push(provider) };
  new Unicode11Addon().activate({ unicode } as unknown as Terminal);
  const [provider] = found;
  if (!provider) {
    throw new Error("The Unicode 11 add-on has no widths.");
  }
  return provider;
}
