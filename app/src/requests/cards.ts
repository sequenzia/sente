import type { OpenRequest, SessionInfo } from "../daemon/api";
import { requestId } from "../sessions";

/** Something that needs the user. */
export interface Card {
  session: SessionInfo;
  /** `null` if the agent waits in its terminal, where only the user can answer. */
  request: OpenRequest | null;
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
    const isOpen = !!session && cardsOf(session).some((open) => cardKey(open) === cardKey(card));
    return isOpen || hold ? [{ ...card, session: session ?? card.session, isOpen }] : [];
  });
  const shown = new Set(kept.map(cardKey));
  const added = [...sessions]
    .sort((a, b) => a.changed_at - b.changed_at)
    .flatMap(cardsOf)
    .filter((card) => !shown.has(cardKey(card)));
  return [...kept, ...added];
}

function cardsOf(session: SessionInfo): Card[] {
  if (session.interface === "terminal") {
    return session.state.type === "needs_you" ? [{ session, request: null, isOpen: true }] : [];
  }
  return session.waiting.map((request) => ({ session, request, isOpen: true }));
}

export function cardKey({ session, request }: Card): string {
  return request ? `${session.id} ${requestId(request)}` : session.id;
}
