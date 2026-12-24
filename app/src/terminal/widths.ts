import { Unicode11Addon } from "@xterm/addon-unicode11";
import type { IUnicodeVersionProvider, Terminal } from "@xterm/xterm";

const JOINER = 0x200d;
const AS_EMOJI = 0xfe0f;

/**
 * Counts characters like herdr-core does, because lines wrap in the wrong place otherwise: Unicode
 * 11, and a joined emoji such as 👩‍💻 as one character of two cells.
 */
export function setWidths(terminal: Terminal): void {
  terminal.unicode.register(withJoinedEmoji(unicode11()));
  terminal.unicode.activeVersion = "sente";
}

export function withJoinedEmoji(base: IUnicodeVersionProvider): IUnicodeVersionProvider {
  return {
    version: "sente",
    wcwidth: (code) => base.wcwidth(code),
    // xterm.js keeps the result as a number: bit 0 joins the character to the one before, bits 1
    // and 2 are the width, and the rest is ours.
    charProperties(code, before) {
      const width = base.wcwidth(code);
      const widthBefore = (before >> 1) & 3;
      const isAfterJoiner = before >> 3 === 1;
      if (before === 0) {
        return width << 1;
      }
      if (code === JOINER) {
        return (1 << 3) | (widthBefore << 1) | 1;
      }
      if (code === AS_EMOJI) {
        return (2 << 1) | 1;
      }
      if (isAfterJoiner) {
        return (Math.max(widthBefore, width) << 1) | 1;
      }
      return width === 0 ? (widthBefore << 1) | 1 : width << 1;
    },
  };
}

/** The add-on only offers its widths to a terminal. */
export function unicode11(): IUnicodeVersionProvider {
  const found: IUnicodeVersionProvider[] = [];
  const unicode = { register: (provider: IUnicodeVersionProvider) => found.push(provider) };
  new Unicode11Addon().activate({ unicode } as unknown as Terminal);
  const [provider] = found;
  if (!provider) {
    throw new Error("The Unicode 11 add-on has no widths.");
  }
  return provider;
}
