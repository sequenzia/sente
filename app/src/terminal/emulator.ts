import { Terminal } from "@xterm/xterm";
import type { Screen } from "../daemon/api";
import type { TerminalLink, Terminals } from "./link";
import { openLinks } from "./links";
import { setWidths } from "./widths";

/** Both agents take this as a new line, and a plain Enter sends the message. */
const SHIFT_ENTER = "\x1b[13;2u";

export function createTerminal(): Terminal {
  const terminal = new Terminal({
    allowProposedApi: true,
    fontFamily: 'ui-monospace, "SF Mono", Menlo, Consolas, monospace',
    fontSize: 13,
    lineHeight: 1.2,
    scrollback: 10_000,
    // Programs choose colors for a light or a dark terminal, and not always for the right one.
    minimumContrastRatio: 4.5,
    // Agents follow the mouse themselves. With Option, the user selects text in the window instead.
    macOptionClickForcesSelection: true,
  });
  setWidths(terminal);
  openLinks(terminal);
  terminal.attachCustomKeyEventHandler((event) => {
    const isNewLine = event.key === "Enter" && event.shiftKey && !event.isComposing;
    if (isNewLine) {
      event.preventDefault();
      if (event.type === "keydown") {
        terminal.input(SHIFT_ENTER);
      }
    }
    return !isNewLine;
  });
  return terminal;
}

/**
 * Tells what the user types or pastes, and leaves out what xterm.js says by itself: answers to
 * questions from the program, and that the focus has changed. herdr-core does both already, once
 * for all windows.
 */
export function onTyped(terminal: Terminal, listener: (text: string) => void): void {
  let isFromUser = false;
  const { coreService } = (terminal as unknown as Internals)._core;
  coreService.onUserInput(() => {
    isFromUser = true;
  });
  terminal.onData((text) => {
    if (isFromUser) {
      isFromUser = false;
      listener(text);
    }
  });
}

/** xterm.js knows which input comes from the user, but does not offer that to others. */
interface Internals {
  _core: { coreService: { onUserInput(listener: () => void): void } };
}

/**
 * Shows a session's terminal. What was shown before stays until there is something new. `onClosed`
 * gets the reason if the connection was lost, and nothing if the program has ended.
 */
export function connect(
  terminal: Terminal,
  { openTerminal }: Terminals,
  session: string,
  screen: Screen,
  onClosed: (reason: string | null) => void,
): TerminalLink {
  let isEmpty = true;
  // Output waits in a queue in xterm.js. This gets a change to its place in that queue.
  const inOrder = (change: () => void) => terminal.write("", change);
  const link = openTerminal(session, screen, (update) => {
    if (isEmpty && (update.type === "output" || update.type === "size")) {
      isEmpty = false;
      inOrder(() => terminal.reset());
    }
    switch (update.type) {
      case "output": {
        const { length } = update.data;
        terminal.write(update.data, () => link.send({ type: "shown", data: length }));
        break;
      }
      case "size": {
        const { columns, rows } = update.data;
        inOrder(() => terminal.resize(columns, rows));
        break;
      }
      case "lost":
        inOrder(() => onClosed(update.data));
        break;
      case "ended":
        inOrder(() => onClosed(null));
        break;
    }
  });
  return link;
}
