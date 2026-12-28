import { type ReactNode, type RefObject, useId, useLayoutEffect } from "react";

interface Props {
  /** To close it from outside, which also returns the focus to where it was. */
  ref: RefObject<HTMLDialogElement | null>;
  title: string;
  /** Classes for its width and height. */
  size: string;
  /** Selects the element that has the focus at first. */
  firstFocus: string;
  /** Esc does not close it. */
  isLocked: boolean;
  onSubmit(): void;
  onClose(): void;
  children: ReactNode;
}

/** A form that covers the page until it is closed. */
export function Dialog({
  ref,
  title,
  size,
  firstFocus,
  isLocked,
  onSubmit,
  onClose,
  children,
}: Props) {
  const heading = useId();
  useLayoutEffect(() => {
    if (ref.current && !ref.current.open) {
      ref.current.showModal();
      ref.current.querySelector<HTMLElement>(firstFocus)?.focus();
    }
  }, [ref, firstFocus]);
  return (
    <dialog
      ref={ref}
      aria-labelledby={heading}
      onCancel={(event) => isLocked && event.preventDefault()}
      onClose={onClose}
      className="m-auto max-h-none max-w-none overflow-clip rounded-2xl border border-line bg-ground text-ink shadow-xl backdrop:bg-black/40"
    >
      <form
        // The size is not on the dialog, because WebKit makes a form with 100% of an unset height flat.
        className={`flex flex-col ${size}`}
        onSubmit={(event) => {
          event.preventDefault();
          onSubmit();
        }}
      >
        <h1 id={heading} className="flex-none px-6 pt-5 pb-3 font-semibold text-lg">
          {title}
        </h1>
        {children}
      </form>
    </dialog>
  );
}
