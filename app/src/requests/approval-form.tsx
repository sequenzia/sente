import { useState } from "react";
import { Button } from "../button";
import type { Approval, ApprovalKind } from "../daemon/api";

/** The same for every agent, so that a button is always where the user expects it. */
const ORDER: ApprovalKind[] = ["allow_once", "deny", "deny_and_stop", "allow_and_remember"];

interface Props {
  approval: Approval;
  isOff: boolean;
  /** Gets the position of the chosen option. */
  onChoose(option: number): void;
}

/**
 * Offers exactly the options that the agent accepts. The ones with a lasting effect are set apart,
 * so that nobody clicks one out of habit.
 */
export function ApprovalForm({ approval, isOff, onChoose }: Props) {
  const [chosen, setChosen] = useState<number | null>(null);
  const options = approval.options
    .map((option, position) => ({ ...option, position }))
    .sort((a, b) => ORDER.indexOf(a.kind) - ORDER.indexOf(b.kind));
  const lasting = options.filter(({ kind }) => kind === "allow_and_remember");
  const others = options.filter(({ kind }) => kind !== "allow_and_remember");
  const props = (position: number) => ({
    isOff,
    isChosen: position === chosen,
    onClick: () => {
      setChosen(position);
      onChoose(position);
    },
  });
  return (
    <div className="flex flex-col items-start gap-3">
      <pre className="max-h-60 w-full overflow-y-auto whitespace-pre-wrap wrap-anywhere rounded-lg bg-waiting-ground px-3 py-2.5 font-mono text-[13px]">
        {approval.summary}
      </pre>
      {approval.reason && <p className="wrap-anywhere text-soft">{approval.reason}</p>}
      <div className="flex flex-wrap gap-2">
        {others.map(({ position, kind, label }) => {
          const isMain = isOff && chosen !== null ? position === chosen : kind === "allow_once";
          return (
            <Button key={position} look={isMain ? "main" : "plain"} {...props(position)}>
              <Label text={label} />
            </Button>
          );
        })}
      </div>
      {lasting.map(({ position, label }) => (
        <Button key={position} look="quiet" {...props(position)}>
          <Label text={label} />
        </Button>
      ))}
    </div>
  );
}

/** Labels can contain code between backticks. */
export function Label({ text }: { text: string }) {
  return text.split("`").map((part, index) =>
    // biome-ignore lint/suspicious/noArrayIndexKey: the parts of a label never move
    index % 2 === 1 ? <code key={index}>{part}</code> : part,
  );
}
