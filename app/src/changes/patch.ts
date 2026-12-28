/** Reads what changed in a file, in Git's own format. */

export interface Line {
  type: "same" | "added" | "removed";
  /** Its number before the change. Missing if it is new. */
  before: number | null;
  /** Its number now. Missing if it is gone. */
  after: number | null;
  text: string;
  /** The file ends here, without a line break. */
  isCutOff: boolean;
}

/** Changed lines with a few lines around them. */
export interface Part {
  /** How many lines before this part are not shown, because they are the same. */
  skipped: number;
  /** What the lines belong to, such as a function, in Git's words. */
  near: string;
  lines: Line[];
}

const HEAD = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@ ?(.*)$/;
const TYPES = { " ": "same", "+": "added", "-": "removed" } as const;

/** Characters that someone could use to make code look like other code. */
const HIDDEN = /[\p{Cc}\u202a-\u202e\u2066-\u2069]/gu;

export function readPatch(patch: string): Part[] {
  const rows = patch.replace(/\n$/, "").split("\n");
  // Files from Windows end each line with one. It only matters if that has changed.
  const isWindows = rows.every((row) => !/^[ +-]/.test(row) || row.endsWith("\r"));
  const parts: Part[] = [];
  let before = 1;
  let after = 1;
  for (const row of rows) {
    const head = HEAD.exec(row);
    const lines = parts.at(-1)?.lines;
    if (head) {
      const [, start, count, now, countNow, near] = head;
      // For a side without lines, Git names the line before.
      const first = Number(start) + (count === "0" ? 1 : 0);
      parts.push({ skipped: Math.max(0, first - before), near: visible(near ?? ""), lines: [] });
      before = first;
      after = Number(now) + (countNow === "0" ? 1 : 0);
    } else if (row.startsWith("\\")) {
      const last = lines?.at(-1);
      if (last) {
        last.isCutOff = true;
      }
    } else if (lines) {
      const type = TYPES[row[0] as keyof typeof TYPES];
      lines.push({
        type,
        before: type === "added" ? null : before++,
        after: type === "removed" ? null : after++,
        text: visible(row.slice(1, isWindows ? -1 : undefined)),
        isCutOff: false,
      });
    }
  }
  return parts;
}

/** Shows what would be invisible, or would change how the text around it looks. */
export function visible(text: string): string {
  return text.replace(HIDDEN, (char) => {
    if (char === "\t") {
      return char;
    }
    const names: Record<string, string> = { "\r": "\\r", "\n": "\\n" };
    return names[char] ?? `\\u{${char.codePointAt(0)?.toString(16)}}`;
  });
}
