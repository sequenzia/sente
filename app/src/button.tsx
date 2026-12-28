import type { ReactNode } from "react";

const LOOKS = {
  plain:
    "min-h-9 rounded-lg border border-line bg-card px-3.5 font-medium not-aria-disabled:hover:bg-raised",
  main: "min-h-9 rounded-lg border border-ink bg-ink px-3.5 font-medium text-ground not-aria-disabled:hover:bg-ink/85",
  quiet:
    "text-start text-[13px] text-soft underline decoration-line underline-offset-3 not-aria-disabled:hover:decoration-current",
};

interface Props {
  look?: keyof typeof LOOKS;
  type?: "button" | "submit";
  /** Unlike a disabled button, this one keeps the keyboard focus. */
  isOff?: boolean;
  /** Stands out from the other buttons that are off, because it was the one chosen. */
  isChosen?: boolean;
  onClick?(): void;
  children: ReactNode;
}

export function Button({
  look = "plain",
  type = "button",
  isOff = false,
  isChosen = false,
  onClick,
  children,
}: Props) {
  return (
    <button
      type={type}
      aria-disabled={isOff || undefined}
      className={`${LOOKS[look]} ${isOff && !isChosen ? "opacity-50" : ""}`}
      onClick={(event) => {
        if (isOff) {
          event.preventDefault();
        } else {
          onClick?.();
        }
      }}
    >
      {children}
    </button>
  );
}

interface LinkProps {
  /** Of a web page, which the window opens in the browser. */
  address: string;
  children: ReactNode;
}

export function ButtonLink({ address, children }: LinkProps) {
  return (
    <a href={address} className={`flex items-center ${LOOKS.plain}`}>
      {children}
    </a>
  );
}
