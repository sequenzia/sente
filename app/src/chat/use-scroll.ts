import { useCallback, useLayoutEffect, useRef, useState } from "react";

/** The user does not have to scroll exactly to the end to be there. */
const CLOSE = 8;

/**
 * Shows the end of a growing chat, until the user scrolls up. After that, nothing on the screen
 * moves. While `isHeld` is set, the `fixed` element does not move either, because the user is about
 * to click in it.
 *
 * `box` must be a `column-reverse` flex box. Its scroll position is 0 at the end and negative
 * above it. New content does not change it, so it only changes when the user scrolls.
 */
export function useScroll(isHeld: boolean) {
  const box = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const fixed = useRef<HTMLDivElement>(null);
  const [isAtEnd, setAtEnd] = useState(true);
  const follows = useRef(true);
  const held = useRef(isHeld);

  const follow = useCallback((value: boolean) => {
    follows.current = value;
    setAtEnd(value);
  }, []);

  useLayoutEffect(() => {
    if (!box.current || !content.current || !fixed.current) {
      return;
    }
    const scroller = box.current;
    const anchor = (element: HTMLElement) => {
      const measure = () =>
        element.getBoundingClientRect().top - scroller.getBoundingClientRect().top;
      return { measure, place: measure() };
    };
    const start = anchor(content.current);
    const pinned = anchor(fixed.current);
    let position = scroller.scrollTop;

    const onScroll = () => {
      const moved = scroller.scrollTop - position;
      if (moved !== 0) {
        position = scroller.scrollTop;
        // Not measured, because content that `settle` has not seen yet may have moved them too.
        start.place -= moved;
        pinned.place -= moved;
        follow(position > -CLOSE);
      }
    };
    const settle = () => {
      const still = held.current ? pinned : follows.current ? null : start;
      if (still) {
        scroller.scrollTop += still.measure() - still.place;
      }
      position = scroller.scrollTop;
      if (position > -CLOSE) {
        follow(true);
      }
      for (const anchor of [start, pinned]) {
        // Positions can be rounded. Taking over such small differences would add them up.
        if (Math.abs(anchor.measure() - anchor.place) >= 1) {
          anchor.place = anchor.measure();
        }
      }
    };

    const observer = new ResizeObserver(settle);
    observer.observe(scroller);
    observer.observe(content.current);
    scroller.addEventListener("scroll", onScroll, { passive: true });
    return () => {
      observer.disconnect();
      scroller.removeEventListener("scroll", onScroll);
    };
  }, [follow]);

  const toEnd = useCallback(() => {
    follow(true);
    box.current?.scrollTo({ top: 0 });
  }, [follow]);

  useLayoutEffect(() => {
    held.current = isHeld;
    if (!isHeld && follows.current) {
      toEnd();
    }
  }, [isHeld, toEnd]);

  /** Leaves everything where it is, because the user wants to read something here. */
  const stay = useCallback(() => follow(false), [follow]);

  return { box, content, fixed, isAtEnd, toEnd, stay };
}
