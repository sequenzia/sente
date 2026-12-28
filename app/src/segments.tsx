export interface Segment<T extends string> {
  value: T;
  name: string;
  count?: number;
}

interface Props<T extends string> {
  /** What is chosen here, for those who cannot see it. */
  label: string;
  segments: readonly Segment<T>[];
  value: T;
  onChange(value: NoInfer<T>): void;
}

/** Buttons of which exactly one is chosen. */
export function Segments<T extends string>({ label, segments, value, onChange }: Props<T>) {
  return (
    // biome-ignore lint/a11y/useSemanticElements: a fieldset is for forms
    <div role="group" aria-label={label} className="flex gap-0.5 rounded-[9px] bg-raised p-0.5">
      {segments.map((segment) => (
        <button
          key={segment.value}
          type="button"
          aria-pressed={segment.value === value}
          onClick={() => onChange(segment.value)}
          className="flex min-h-8 flex-auto flex-wrap content-center justify-center gap-x-1 whitespace-nowrap rounded-[7px] border border-transparent px-2 font-medium text-soft hover:text-ink aria-pressed:border-line aria-pressed:bg-card aria-pressed:text-ink"
        >
          {segment.name}
          {!!segment.count && (
            <span className="font-normal text-soft tabular-nums">
              {" "}
              {segment.count.toLocaleString()}
            </span>
          )}
        </button>
      ))}
    </div>
  );
}
