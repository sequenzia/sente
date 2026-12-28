import type { IBufferRange, Terminal } from "@xterm/xterm";

/** Only ASCII, so that it stops at the frame around a text, or at Chinese punctuation. */
const ADDRESS = /https?:\/\/[a-z0-9[][!#-;=?-[\]_a-z~]*/gi;

/** An address that goes on for more rows than this is cut off. */
const MOST_ROWS = 50;

interface Address {
  address: string;
  range: IBufferRange;
}

/**
 * Opens links with ⌘ and a click, like other terminals. A plain click belongs to the agent, which
 * may open the link itself.
 */
export function openLinks(terminal: Terminal): void {
  const link = {
    activate(event: MouseEvent, address: string) {
      if (event.metaKey) {
        // The window opens it in the browser, and stays where it is.
        window.location.assign(address);
      }
    },
    // The text of a link can say something else than its address.
    hover(_: MouseEvent, address: string) {
      terminal.element?.setAttribute("title", `${address}\n⌘ click to open`);
    },
    leave() {
      terminal.element?.removeAttribute("title");
    },
  };
  terminal.options.linkHandler = link;
  terminal.registerLinkProvider({
    provideLinks(line, callback) {
      const found = addressesAt(terminal, line - 1);
      callback(found.map(({ address, range }) => ({ ...link, text: address, range })));
    },
  });
}

/** The addresses that are written out in this row, or in the long line that it is a part of. */
export function addressesAt(terminal: Terminal, row: number): Address[] {
  const { active } = terminal.buffer;
  let first = row;
  while (active.getLine(first)?.isWrapped && row - first < MOST_ROWS) {
    first -= 1;
  }
  let text = "";
  const cells: IBufferRange["start"][] = [];
  for (let y = first; y - row < MOST_ROWS; y += 1) {
    const line = active.getLine(y);
    if (!line || (y > first && !line.isWrapped)) {
      break;
    }
    for (let x = 0; x < line.length; x += 1) {
      const characters = line.getCell(x)?.getChars() || " ";
      text += characters;
      cells.push(...Array.from({ length: characters.length }, () => ({ x: x + 1, y: y + 1 })));
    }
  }
  return [...text.matchAll(ADDRESS)].flatMap(({ 0: found, index }) => {
    const address = withoutPunctuation(found);
    const start = cells[index];
    const end = cells[index + address.length - 1];
    return start && end ? [{ address, range: { start, end } }] : [];
  });
}

/** Leaves out what belongs to the sentence around the address, such as a bracket or a period. */
function withoutPunctuation(found: string): string {
  let address = found;
  while (
    /[.,:;!?'*]$/.test(address) ||
    closesTooMuch(address, "(", ")") ||
    closesTooMuch(address, "[", "]")
  ) {
    address = address.slice(0, -1);
  }
  return address;
}

function closesTooMuch(address: string, open: string, close: string): boolean {
  return address.endsWith(close) && address.split(close).length > address.split(open).length;
}
