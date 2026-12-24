import type { Terminal } from "@xterm/xterm";

/** ⌘C for programs that know more keys than a plain terminal has. */
const COMMAND_C = "\x1b[99;9u";

/**
 * Returns what ⌘C does if nothing is selected in the window. Agents that follow the mouse show a
 * selection of their own, and copy it then. Says whether the program can take the key.
 */
export function copyInProgram(terminal: Terminal): () => boolean {
  const takesMoreKeys = followKeys(terminal);
  return () => {
    const takesIt = takesMoreKeys();
    if (takesIt) {
      terminal.input(COMMAND_C);
    }
    return takesIt;
  };
}

/** Others, such as an editor that an agent opens, would misread the key as commands. */
function followKeys({ parser }: Terminal): () => boolean {
  const wishes: number[] = [];
  parser.registerCsiHandler({ prefix: ">", final: "u" }, ([wish]) => {
    wishes.push(Number(wish));
    return true;
  });
  parser.registerCsiHandler({ prefix: "<", final: "u" }, ([count]) => {
    wishes.splice(-(Number(count) || 1));
    return true;
  });
  parser.registerCsiHandler({ prefix: "=", final: "u" }, ([wish, how]) => {
    const last = wishes.pop() ?? 0;
    const added = Number(wish);
    wishes.push(how === 2 ? last | added : how === 3 ? last & ~added : added);
    return true;
  });
  return () => ((wishes.at(-1) ?? 0) & 1) === 1;
}

/** Pastes a text without letting it press any keys. */
export function paste(terminal: Terminal, text: string): void {
  terminal.paste(harmless(text, terminal.modes.bracketedPasteMode));
}

export function harmless(text: string, takesLines: boolean): string {
  // Escape codes could end the paste early, and the rest would count as typed.
  const plain = text.replace(/(?![\t\r\n])\p{Cc}/gu, "");
  // While an agent starts, it would take every line break as Enter.
  return takesLines ? plain : plain.replace(/[\r\n]+/g, " ");
}

/** Tells what a program wants on the clipboard. It never learns what is there. */
export function onCopied(terminal: Terminal, listener: (text: string) => void): void {
  terminal.parser.registerOscHandler(52, (data) => {
    const [target = "", encoded = ""] = data.split(";");
    // The others are for text that is only selected, which a Mac does not have.
    const isForClipboard = target === "" || target.includes("c");
    const text = isForClipboard && encoded !== "?" ? decode(encoded) : null;
    if (text) {
      listener(text);
    }
    return true;
  });
}

function decode(encoded: string): string | null {
  try {
    const bytes = Uint8Array.from(atob(encoded), (byte) => byte.charCodeAt(0));
    return new TextDecoder().decode(bytes);
  } catch {
    // A program can send anything.
    return null;
  }
}
