import type { SessionInfo } from "../daemon/api";
import type { Daemon } from "../daemon/connection";
import { isInTurn } from "../sessions";
import { type Notice, noticeOf } from "./notices";

/** `undecided` until the user has answered the system's question. */
export type Permission = "on" | "off" | "undecided" | "unavailable";

/** What telling the user something needs from the program around the page. */
export interface Notifications {
  permission(): Promise<Permission>;
  /** Lets the system ask the user, which it does only once. Ends with the answer. */
  askToNotify(): Promise<Permission>;
  /** Replaces the one that is shown for the same session. */
  notify(notice: Notice): void;
  withdraw(session: string): void;
  /** There is one listener. A new one replaces it. */
  onNoticeClick(listener: (session: string) => void): void;
  openNotificationSettings(): void;
  /** Shows a number on the app's icon, or none for 0. */
  showWaiting(count: number): void;
  /** Brings the window to the front. */
  show(): Promise<void>;
}

/** Tells the user what happens in sessions that they are not looking at. */
export class Notifier {
  #daemon: Daemon;
  #shell: Notifications;
  #hasFocus: () => boolean;
  #onPermission: (permission: Permission) => void;
  #sessions: readonly SessionInfo[] = [];
  /** The ones that can still be on the screen, by session. */
  #notices = new Map<string, Notice>();
  #waiting = 0;
  #hasAsked = false;

  constructor(
    daemon: Daemon,
    shell: Notifications,
    hasFocus: () => boolean,
    onPermission: (permission: Permission) => void,
  ) {
    this.#daemon = daemon;
    this.#shell = shell;
    this.#hasFocus = hasFocus;
    this.#onPermission = onPermission;
  }

  /** Returns how to stop it. */
  start(): () => void {
    this.#shell.onNoticeClick((session) => {
      if (this.#sessions.some(({ id }) => id === session)) {
        this.#daemon.open(session);
      }
      void this.#shell.show();
    });
    this.focused();
    this.#update();
    return this.#daemon.subscribe(() => this.#update());
  }

  /** The user is back, maybe from the system's settings. */
  focused(): void {
    this.#look();
    void this.#shell.permission().then(this.#onPermission);
  }

  /** This runs for every piece of a reply, so it must be quick if no session has changed. */
  #update(): void {
    const { sessions } = this.#daemon.snapshot();
    if (sessions !== this.#sessions) {
      const before = new Map(this.#sessions.map((session) => [session.id, session]));
      this.#sessions = sessions;
      for (const session of sessions) {
        const earlier = before.get(session.id);
        before.delete(session.id);
        if (earlier && earlier.state.type !== session.state.type) {
          this.#changed(earlier, session);
        }
      }
      for (const removed of before.keys()) {
        this.#withdraw(removed);
      }
      this.#count();
      if (!this.#hasAsked && sessions.some(isInTurn)) {
        this.#hasAsked = true;
        void this.#ask();
      }
    }
    this.#look();
  }

  #changed(before: SessionInfo, after: SessionInfo): void {
    const notice = noticeOf(before, after);
    if (notice && !this.#isLookingAt(after.id)) {
      this.#notices.set(after.id, notice);
      this.#shell.notify(notice);
    } else {
      this.#withdraw(after.id);
    }
  }

  /** The overview shows the state of every session. */
  #isLookingAt(session: string): boolean {
    const { chat } = this.#daemon.snapshot();
    return this.#hasFocus() && (chat === null || chat.session === session);
  }

  #look(): void {
    for (const session of this.#notices.keys()) {
      if (this.#isLookingAt(session)) {
        this.#withdraw(session);
      }
    }
  }

  #withdraw(session: string): void {
    if (this.#notices.delete(session)) {
      this.#shell.withdraw(session);
    }
  }

  #count(): void {
    const waiting = this.#sessions.filter(({ state }) => state.type === "needs_you").length;
    if (waiting !== this.#waiting) {
      this.#waiting = waiting;
      this.#shell.showWaiting(waiting);
    }
  }

  /** Once an agent is at work, the user can tell what the notifications would be about. */
  async #ask(): Promise<void> {
    if ((await this.#shell.permission()) !== "undecided") {
      return;
    }
    const permission = await this.#shell.askToNotify();
    this.#onPermission(permission);
    if (permission === "on") {
      // The system has dropped what came before the answer.
      for (const notice of this.#notices.values()) {
        this.#shell.notify(notice);
      }
    }
  }
}
