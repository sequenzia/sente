import { expect, test } from "vitest";
import { createTerminal } from "./emulator";
import { addressesAt } from "./links";

async function show(text: string, columns = 80) {
  const terminal = createTerminal();
  terminal.resize(columns, 24);
  await new Promise<void>((done) => terminal.write(text, done));
  return terminal;
}

test("an address ends where the text around it goes on", async () => {
  const cases = {
    "see https://example.com/a?b=c&d=%20#e.": "https://example.com/a?b=c&d=%20#e",
    "(https://example.com/a)": "https://example.com/a",
    "https://example.com/a_(b)": "https://example.com/a_(b)",
    "[docs](https://example.com/a_(b)).": "https://example.com/a_(b)",
    "**http://localhost:5173/**": "http://localhost:5173/",
    '"https://example.com", he said': "https://example.com",
    "│ https://example.com/a│": "https://example.com/a",
    "见https://example.com/a。好": "https://example.com/a",
    "http://[::1]:80/a": "http://[::1]:80/a",
    "https:// and file:///etc/hosts": undefined,
  };
  for (const [text, address] of Object.entries(cases)) {
    const found = addressesAt(await show(text), 0);
    expect(found.map(({ address }) => address)).toEqual(address ? [address] : []);
  }
});

test("an address covers its own cells, also after wide characters", async () => {
  const [found] = addressesAt(await show("日本 👩🏽‍💻 https://a.bc/d e"), 0);
  expect(found?.range).toEqual({ start: { x: 9, y: 1 }, end: { x: 22, y: 1 } });
});

test("a long address is found from each of its rows, and the next line is not part of it", async () => {
  // It ends in the last column, so there is no space after it.
  const terminal = await show("go https://example.com/abcdefghijklmnopq\r\nrs", 20);
  const range = { start: { x: 4, y: 1 }, end: { x: 20, y: 2 } };
  const all = [{ address: "https://example.com/abcdefghijklmnopq", range }];
  expect(addressesAt(terminal, 0)).toEqual(all);
  expect(addressesAt(terminal, 1)).toEqual(all);
  expect(addressesAt(terminal, 2)).toEqual([]);
});
