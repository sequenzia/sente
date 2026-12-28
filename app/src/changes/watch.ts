import type { Changes } from "../daemon/api";
import { RefusedError } from "../daemon/connection";

/** What is known about a session's changes. */
export interface Listed {
  /** Missing until the first answer. Replaced only if something has changed. */
  changes: Changes | null;
  /** Why the daemon could not list them. */
  problem: string | null;
}

/**
 * Keeps the list of a session's changes up to date. It asks for one at a time, because reading a
 * large repository can take a while.
 */
export class ChangesWatch {
  #ask: () => Promise<Changes>;
  #onListed: (listed: Listed) => void;
  #listed: Listed = { changes: null, problem: null };
  #isAsking = false;
  #isOutdated = false;

  constructor(ask: () => Promise<Changes>, onListed: (listed: Listed) => void) {
    this.#ask = ask;
    this.#onListed = onListed;
  }

  /** Asks again, now or right after the answer that is on its way. */
  readonly refresh = async (): Promise<void> => {
    this.#isOutdated = true;
    if (this.#isAsking) {
      return;
    }
    this.#isAsking = true;
    while (this.#isOutdated) {
      this.#isOutdated = false;
      await this.#load();
    }
    this.#isAsking = false;
  };

  async #load(): Promise<void> {
    const { changes, problem } = this.#listed;
    try {
      const next = await this.#ask();
      if (problem !== null || !changes || !isSame(changes, next)) {
        this.#show({ changes: next, problem: null });
      }
    } catch (error) {
      // Without a connection, the page says so, and asks again once there is one.
      if (error instanceof RefusedError && error.message !== problem) {
        this.#show({ changes, problem: error.message });
      }
    }
  }

  #show(listed: Listed): void {
    this.#listed = listed;
    this.#onListed(listed);
  }
}

/** The snapshot covers the files and the commits. */
function isSame(a: Changes, b: Changes): boolean {
  return (
    a.snapshot === b.snapshot &&
    a.branch === b.branch &&
    a.problems.join("\n") === b.problems.join("\n")
  );
}
