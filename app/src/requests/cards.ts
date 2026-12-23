import type { OpenRequest, SessionInfo } from "../daemon/api";
import { requestId } from "../sessions";

/** An approval or question in the overview. */
export interface Card {
  session: SessionInfo;
  request: OpenRequest;
  /** False once it was answered, here or elsewhere, or the agent no longer needs an answer. */
  isOpen: boolean;
}

/**
 * Updates the cards without moving any. While `hold` is set, closed cards stay too. Otherwise the
 * next card would slide under the pointer, and a second click would answer the wrong request.
 */
export function arrange(
  cards: readonly Card[],
  sessions: readonly SessionInfo[],
  hold: boolean,
): Card[] {
  const kept = cards.flatMap((card): Card[] => {
    const session = sessions.find(({ id }) => id === card.session.id);
    const isOpen = !!session?.waiting.some((open) => requestId(open) === requestId(card.request));
    return isOpen || hold ? [{ ...card, session: session ?? card.session, isOpen }] : [];
  });
  const shown = new Set(kept.map(cardKey));
  const added = [...sessions]
    .sort((a, b) => a.changed_at - b.changed_at)
    .flatMap((session) => session.waiting.map((request) => ({ session, request, isOpen: true })))
    .filter((card) => !shown.has(cardKey(card)));
  return [...kept, ...added];
}

export function cardKey({ session, request }: Card): string {
  return `${session.id} ${requestId(request)}`;
}
