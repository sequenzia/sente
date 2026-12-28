import { type RefObject, useLayoutEffect, useRef, useState } from "react";

export const TAB = 4;

/**
 * How many rows a line of code takes. Lines are only drawn when they are close to the visible part,
 * and a wrong guess about the others would make the page jump while the user scrolls.
 */
export function countRows(text: string, columns: number): number {
  if (text.length * TAB <= columns) {
    return 1;
  }
  let rows = 1;
  let used = 0;
  // A line breaks before a word that does not fit. Only a word that is longer than a row is cut.
  for (const word of text.replaceAll("\t", " ".repeat(TAB)).split(/(?<=\s)(?=\S)/)) {
    const width = word.trimEnd().length;
    if (used > 0 && used + width > columns) {
      rows += 1;
      used = 0;
    }
    const cuts = Math.max(0, Math.ceil(width / columns) - 1);
    rows += cuts;
    used += word.length - cuts * columns;
  }
  return rows;
}

interface Columns {
  /** For the element that is as wide as a line of code. */
  line: RefObject<HTMLDivElement | null>;
  /** For an element that is 100 characters wide. */
  ruler: RefObject<HTMLDivElement | null>;
  columns: number;
}

/** How many characters fit in a row. */
export function useColumns(): Columns {
  const line = useRef<HTMLDivElement>(null);
  const ruler = useRef<HTMLDivElement>(null);
  const [columns, setColumns] = useState(80);
  useLayoutEffect(() => {
    if (!line.current || !ruler.current) {
      return;
    }
    const element = line.current;
    const character = ruler.current.getBoundingClientRect().width / 100;
    const measure = () => {
      const { width } = element.getBoundingClientRect();
      // A hidden view has no width.
      if (width > 0) {
        setColumns(Math.max(1, Math.floor(width / character)));
      }
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  return { line, ruler, columns };
}
