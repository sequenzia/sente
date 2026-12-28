/** How changed files are named and described. */

import type { Change, ChangedFile, ChangeKind } from "../daemon/api";
import { visible } from "./patch";

const KINDS: Record<ChangeKind["type"], string> = {
  added: "New",
  changed: "",
  deleted: "Deleted",
  renamed: "Renamed",
};

export function kindName({ kind }: ChangedFile): string {
  return KINDS[kind.type];
}

/** Git separates folders with a slash on every system. */
export function splitPath(path: string): { folder: string; name: string } {
  const end = path.lastIndexOf("/") + 1;
  return { folder: visible(path.slice(0, end)), name: visible(path.slice(end)) };
}

/** What to say about a change besides its lines. */
export function describe({ kind }: ChangedFile, change: Change): string[] {
  const notes: string[] = [];
  if (kind.type === "renamed") {
    notes.push(`Renamed from ${visible(kind.data.from)}`);
  }
  switch (change.type) {
    case "text":
      if (change.data.patch === "") {
        notes.push(UNCHANGED[kind.type]);
      }
      break;
    case "binary": {
      const { before, after } = change.data;
      notes.push(`This file is not text, so its content is not shown. ${sizes(before, after)}`);
      break;
    }
    case "too_large":
      notes.push("This change is too large to show here.");
      break;
  }
  return notes;
}

/** Why there are no changed lines. */
const UNCHANGED: Record<ChangeKind["type"], string> = {
  added: "The file is empty.",
  changed: "Only the file's permissions have changed.",
  deleted: "The file was empty.",
  renamed: "Its content is the same.",
};

function sizes(before: number | null, after: number | null): string {
  if (before === null || after === null) {
    const size = before ?? after;
    return size === null ? "" : `${after === null ? "It had" : "It has"} ${bytes(size)}.`;
  }
  return `It had ${bytes(before)}, and now has ${bytes(after)}.`;
}

/** Counts like the Finder. */
export function bytes(size: number): string {
  if (size < 1000) {
    return size === 1 ? "1 byte" : `${size} bytes`;
  }
  const units = ["KB", "MB", "GB"];
  let value = size / 1000;
  while (value >= 999.95 && units.length > 1) {
    value /= 1000;
    units.shift();
  }
  return `${value.toLocaleString(undefined, { maximumFractionDigits: 1 })} ${units[0]}`;
}
