import type { Colors, Screen, TerminalSize } from "../daemon/api";

export type TerminalInput =
  | { type: "typed"; data: string }
  /** The size of this window's terminal. The window that was used last decides. */
  | { type: "size"; data: TerminalSize }
  | { type: "focus"; data: boolean }
  | { type: "colors"; data: Colors }
  /** This many bytes of output have been shown. Without this, the output stops after a while. */
  | { type: "shown"; data: number };

export type TerminalUpdate =
  /** The first output draws the current picture. */
  | { type: "output"; data: Uint8Array }
  /** Applies to all output after it, which starts with a new picture. */
  | { type: "size"; data: TerminalSize }
  | { type: "ended" }
  /** The connection was lost, for this reason. The program may still run. */
  | { type: "lost"; data: string };

/** A connection to one terminal. */
export interface TerminalLink {
  send(input: TerminalInput): void;
  /** Nothing arrives after this. The program keeps running. */
  close(): void;
}

/** What a terminal needs from the program around the page. */
export interface Terminals {
  /** Closes the one that was open before. */
  openTerminal(
    session: string,
    screen: Screen,
    onUpdate: (update: TerminalUpdate) => void,
  ): TerminalLink;
  /** Puts a text on the clipboard, also without a click or a key press before. */
  copy(text: string): void;
}
