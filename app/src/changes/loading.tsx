/** Only shows after a moment, because it would just flicker if the answer comes at once. */
export function Loading({ children }: { children: string }) {
  return (
    <p role="status" className="animate-late px-5 py-3 text-soft">
      {children}
    </p>
  );
}
