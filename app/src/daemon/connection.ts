import { add, EMPTY, type Log, withoutUnfinished } from "../chat/log";
import { withNewReplies } from "../sessions";
import type {
  AgentModels,
  AgentUsage,
  ClientMessage,
  DaemonMessage,
  ErrorCode,
  Reply,
  Request,
  SessionEvent,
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
  /** What each agent offered when it last started. */
  models: readonly AgentModels[];
  chat: Chat | null;
  /** The sessions with a reply that arrived while they were not open. */
  unread: ReadonlySet<string>;
}

/** The session that the user has open. */
export interface Chat {
  session: string;
  log: Log;
  /** Why the log could not be loaded. */
  problem: string | null;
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
  #snapshot: Snapshot = {
    status: { type: "connecting" },
    sessions: [],
    usage: [],
    models: [],
    chat: null,
    unread: new Set(),
  };
  #listeners = new Set<() => void>();
  #waiting = new Map<number, Waiting>();
  #nextId = 1;
  #nextFrame: (run: () => void) => void;
  #isWaitingForFrame = false;
  #isEnding = false;

  constructor(
    shell: Shell,
    nextFrame: (run: () => void) => void = (run) => requestAnimationFrame(run),
  ) {
    this.#shell = shell;
    this.#nextFrame = nextFrame;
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
      return;
    }
    const { chat } = this.#snapshot;
    if (chat) {
      await this.#load({ ...chat, log: withoutUnfinished(chat.log), problem: null });
    }
  }

  /** Shows this session's chat, or none. */
  open(session: string | null): void {
    const before = this.#snapshot.chat?.session ?? null;
    if (session === before) {
      return;
    }
    if (before) {
      // If this fails, the connection is gone and nothing is open any more.
      this.request({ type: "close_session", data: { session: before } }).catch(() => {});
    }
    if (session) {
      const unread = new Set(this.#snapshot.unread);
      unread.delete(session);
      this.#change({ unread });
      void this.#load({ session, log: EMPTY, problem: null });
    } else {
      this.#change({ chat: null });
    }
  }

  /** Asks for everything that is not in the log yet. */
  async #load(chat: Chat): Promise<void> {
    this.#change({ chat });
    const { session, log } = chat;
    try {
      await this.request({ type: "open_session", data: { session, after: log.last } });
    } catch (error) {
      const { chat } = this.#snapshot;
      // Without a connection, the page says so, and loads this again once there is one.
      if (error instanceof RefusedError && chat?.session === session) {
        this.#change({ chat: { ...chat, problem: error.message } });
      }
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

  /** Stops every agent and the daemon. This connection is of no use after that. */
  async end(): Promise<void> {
    this.#isEnding = true;
    // The daemon can be gone before its answer arrives, which means the same.
    const data = { force: true, keep_terminals: false };
    await this.request({ type: "shutdown", data }).catch(() => {});
  }

  #receive(message: DaemonMessage): void {
    switch (message.type) {
      case "reply": {
        const { id, reply } = message.data;
        if (reply.type === "overview") {
          const { sessions, usage, models } = reply.data;
          const status = { type: "connected" } as const;
          this.#change({ status, usage, models, ...this.#sessions(sessions) });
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
        this.#change(this.#sessions([...others, message.data]));
        break;
      }
      case "events": {
        const { chat } = this.#snapshot;
        if (chat?.session === message.data.session) {
          this.#addEvents(chat, message.data.events);
        }
        break;
      }
      case "plan_usage": {
        const others = this.#snapshot.usage.filter(({ agent }) => agent !== message.data.agent);
        this.#change({ usage: [...others, message.data] });
        break;
      }
      case "models": {
        const others = this.#snapshot.models.filter(({ agent }) => agent !== message.data.agent);
        this.#change({ models: [...others, message.data] });
        break;
      }
    }
  }

  #sessions(sessions: readonly SessionInfo[]): Partial<Snapshot> {
    const { unread, sessions: before, chat } = this.#snapshot;
    return { sessions, unread: withNewReplies(unread, before, sessions, chat?.session) };
  }

  #closed(lasted: number): void {
    const message = "The connection to Sente's background program was lost.";
    const waiting = [...this.#waiting.values()];
    this.#waiting.clear();
    for (const { reject } of waiting) {
      reject(new Error(message));
    }
    // Connecting again would start a new daemon.
    if (this.#isEnding) {
      return;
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

  /**
   * Tells the page at most once per frame. A fast reply can arrive in hundreds of pieces a second,
   * and drawing each one could take longer than the time until the next, which freezes the page.
   */
  #addEvents(chat: Chat, events: readonly SessionEvent[]): void {
    this.#snapshot = { ...this.#snapshot, chat: { ...chat, log: add(chat.log, events) } };
    if (!this.#isWaitingForFrame) {
      this.#isWaitingForFrame = true;
      this.#nextFrame(() => {
        this.#isWaitingForFrame = false;
        this.#change({});
      });
    }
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
