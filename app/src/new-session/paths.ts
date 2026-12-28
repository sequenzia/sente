/** Finding a folder by typing. */

import type { Subfolder } from "../daemon/api";

/** Splits what was typed into a folder, and what a name in it has to contain. */
export function split(text: string): { folder: string; name: string } {
  const end = Math.max(text.lastIndexOf("/"), text.lastIndexOf("\\")) + 1;
  return { folder: text.slice(0, end), name: text.slice(end) };
}

/** Ready for typing the name of a folder inside this one. */
export function inside(path: string): string {
  return /[/\\]$/.test(path) ? path : `${path}/`;
}

export function matching(subfolders: readonly Subfolder[], name: string): Subfolder[] {
  const wanted = name.toLowerCase();
  return subfolders.filter((subfolder) => subfolder.name.toLowerCase().includes(wanted));
}

/** The folder that was typed: one with exactly this name, or the only one that matches. */
export function typed(subfolders: readonly Subfolder[], name: string): Subfolder | undefined {
  const matches = matching(subfolders, name);
  return (
    subfolders.find((subfolder) => subfolder.name === name) ??
    (matches.length === 1 ? matches[0] : undefined)
  );
}
