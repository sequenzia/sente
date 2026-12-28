import { RefusedError } from "../daemon/connection";

/** Something that the daemon has to look up, as far as it is known. */
export interface Known<T> {
  /** Missing until the first answer. Replaced only if something has changed. */
  value: T | null;
  /** Why the daemon could not look it up. */
  problem: string | null;
}

export const UNKNOWN: Known<never> = { value: null, problem: null };

/** Keeps something up to date. It asks one question at a time, because an answer can take a while. */
export class Watch<T> {
  #ask: () => Promise<T>;
  #isSame: (a: T, b: T) => boolean;
  #onKnown: (known: Known<T>) => void;
  #known: Known<T> = UNKNOWN;
  #asking: Promise<void> | null = null;
  #isOutdated = false;
  #told = 0;

  constructor(
    ask: () => Promise<T>,
    isSame: (a: T, b: T) => boolean,
    onKnown: (known: Known<T>) => void,
  ) {
    this.#ask = ask;
    this.#isSame = isSame;
    this.#onKnown = onKnown;
  }

  get known(): Known<T> {
    return this.#known;
  }

  /** Asks again, now or right after the answer that is on its way. Ends with the newest answer. */
  readonly refresh = (): Promise<void> => {
    this.#isOutdated = true;
    this.#asking ??= this.#loadAll();
    return this.#asking;
  };

  /** Takes over what is known from elsewhere. An answer that is on its way is older. */
  tell(value: T): void {
    this.#told += 1;
    this.#isOutdated ||= this.#asking !== null;
    this.#show({ value, problem: null });
  }

  async #loadAll(): Promise<void> {
    while (this.#isOutdated) {
      this.#isOutdated = false;
      await this.#load();
    }
    this.#asking = null;
  }

  async #load(): Promise<void> {
    const told = this.#told;
    try {
      const next = await this.#ask();
      const { value, problem } = this.#known;
      if (told === this.#told && (problem !== null || !value || !this.#isSame(value, next))) {
        this.#show({ value: next, problem: null });
      }
    } catch (error) {
      const { value, problem } = this.#known;
      // Without a connection, the page says so, and asks again once there is one.
      if (told === this.#told && error instanceof RefusedError && error.message !== problem) {
        this.#show({ value, problem: error.message });
      }
    }
  }

  #show(known: Known<T>): void {
    this.#known = known;
    this.#onKnown(known);
  }
}
