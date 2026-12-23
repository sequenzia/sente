import type {
  AgentUsage,
  ClientMessage,
  DaemonMessage,
  ErrorCode,
  Reply,
  Request,
  SessionInfo,
} from "./api";

/** What the page hears from the program around it, in order. */
export type Update = { type: "message"; data: DaemonMessage } | { type: "closed" };

/** What the page needs from the program around it. */
export interface Shell {
  /** Starts the daemon if there is none. */
  connect(onUpdate: (update: Update) => void): Promise<void>;
  send(message: ClientMessage): Promise<void>;
}

export type Status = { type: "connecting" | "connected" } | { type: "failed"; message: string };

/** Everything the daemon has told us. Replaced as a whole, and never changed. */
export interface Snapshot {
  status: Status;
  sessions: readonly SessionInfo[];
  usage: readonly AgentUsage[];
}

/** The daemon understood a request and refused it. */
export class RefusedError extends Error {
  constructor(
    readonly code: ErrorCode,
    message: string,
  ) {
    super(message);
  }
}

interface Waiting {
  resolve(reply: Reply): void;
  reject(error: Error): void;
}

/** A daemon that ends sooner than this would probably end again right away. */
const SHORTEST_CONNECTION = 5000;

export class Daemon {
  #shell: Shell;
  #snapshot: Snapshot = { status: { type: "connecting" }, sessions: [], usage: [] };
  #listeners = new Set<() => void>();
  #waiting = new Map<number, Waiting>();
  #nextId = 1;

  constructor(shell: Shell) {
    this.#shell = shell;
  }

  readonly snapshot = (): Snapshot => this.#snapshot;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };

  async connect(): Promise<void> {
    this.#change({ status: { type: "connecting" } });
    const started = Date.now();
    try {
      await this.#shell.connect((update) => {
        if (update.type === "message") {
          this.#receive(update.data);
        } else {
          this.#closed(Date.now() - started);
        }
      });
      await this.request({ type: "watch_sessions" });
    } catch (error) {
      this.#change({ status: { type: "failed", message: messageOf(error) } });
    }
  }

  /** Rejects with a {@link RefusedError} if the daemon refuses. */
  request(request: Request): Promise<Reply> {
    const id = this.#nextId++;
    return new Promise((resolve, reject) => {
      this.#waiting.set(id, { resolve, reject });
      this.#shell.send({ id, request }).catch((error) => {
        this.#waiting.delete(id);
        reject(new Error(messageOf(error)));
      });
    });
  }

  #receive(message: DaemonMessage): void {
    switch (message.type) {
      case "reply": {
        const { id, reply } = message.data;
        if (reply.type === "overview") {
          this.#change({ status: { type: "connected" }, ...reply.data });
        }
        this.#take(id)?.resolve(reply);
        break;
      }
      case "refused": {
        const { id, error } = message.data;
        this.#take(id)?.reject(new RefusedError(error.code, error.message));
        break;
      }
      case "session": {
        const others = this.#snapshot.sessions.filter(({ id }) => id !== message.data.id);
        this.#change({ sessions: [...others, message.data] });
        break;
      }
      case "plan_usage": {
        const others = this.#snapshot.usage.filter(({ agent }) => agent !== message.data.agent);
        this.#change({ usage: [...others, message.data] });
        break;
      }
    }
  }

  #closed(lasted: number): void {
    const message = "The connection to Sente's background program was lost.";
    const waiting = [...this.#waiting.values()];
    this.#waiting.clear();
    for (const { reject } of waiting) {
      reject(new Error(message));
    }
    if (lasted >= SHORTEST_CONNECTION) {
      void this.connect();
    } else {
      this.#change({ status: { type: "failed", message } });
    }
  }

  #take(id: number): Waiting | undefined {
    const waiting = this.#waiting.get(id);
    this.#waiting.delete(id);
    return waiting;
  }

  #change(change: Partial<Snapshot>): void {
    this.#snapshot = { ...this.#snapshot, ...change };
    for (const listener of this.#listeners) {
      listener();
    }
  }
}

/** Tauri rejects with plain strings. */
export function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
