import { type FocusEvent, useLayoutEffect, useState } from "react";
import type { SessionInfo } from "../daemon/api";
import { arrange } from "./cards";

/**
 * The open requests of some sessions, as cards. Answered ones stay until the pointer and the focus
 * have left the element that gets `area`. `sessions` must be the same array until something changes.
 */
export function useCards(sessions: readonly SessionInfo[]) {
  const [isPointed, setPointed] = useState(false);
  const [isFocused, setFocused] = useState(false);
  const isHeld = isPointed || isFocused;
  const [cards, setCards] = useState(() => arrange([], sessions, false));
  useLayoutEffect(() => setCards((cards) => arrange(cards, sessions, isHeld)), [sessions, isHeld]);
  const area = {
    onPointerEnter: () => setPointed(true),
    onPointerLeave: () => setPointed(false),
    onFocus: (event: FocusEvent) => setFocused(event.target.matches(":focus-visible")),
    onBlur: (event: FocusEvent) => setFocused(isInside(event)),
  };
  return { cards, isHeld, area };
}

/** Whether the focus only moves to another place in the same element. */
function isInside(event: FocusEvent): boolean {
  return event.currentTarget.contains(event.relatedTarget) && event.relatedTarget !== null;
}
