import { useId } from "react";
import { Button } from "../button";
import { age } from "../sessions";
import { useNow } from "../use-now";
import { CardHead } from "./card-head";
import type { Card } from "./cards";

interface Props {
  card: Card;
  onOpen(session: string): void;
}

/** An agent that waits in its terminal. Only the user can answer there, so this has no answers. */
export function TerminalCard({ card: { session, isOpen }, onOpen }: Props) {
  const now = useNow();
  const heading = useId();
  const reason = session.detail ?? "waits for you in its terminal";
  const sentence = reason.replace(/^./, (first) => first.toUpperCase());
  return (
    <section
      aria-labelledby={heading}
      className="flex flex-col gap-3.5 rounded-xl border border-line bg-card px-5 pt-4.5 pb-5"
    >
      <CardHead
        id={heading}
        session={session}
        // Has a fixed place, because a card that grows would push others under the pointer.
        status={isOpen ? age(session.changed_at, now) : "No longer needs you"}
        onOpen={onOpen}
      />
      <p className="line-clamp-4 wrap-anywhere rounded-lg bg-waiting-ground px-3 py-2.5">
        {sentence}
      </p>
      <div>
        <Button look="main" onClick={() => onOpen(session.id)}>
          Open terminal
        </Button>
      </div>
    </section>
  );
}
