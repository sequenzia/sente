/** What happens when the user wants to quit the app. */

import type { Daemon } from "../daemon/connection";
import { isAtWork } from "../sessions";

/** What quitting needs from the program around the page. */
export interface Quitting {
  /** There is one listener. A new one replaces it. */
  onQuit(listener: () => void): void;
  /** Brings the window to the front. */
  show(): Promise<void>;
  /** Ends the app. The agents keep running. */
  quit(): Promise<void>;
}

/** Quits right away if no agent is at work, and calls `ask` with the sessions otherwise. */
export function listen(daemon: Daemon, shell: Quitting, ask: (sessions: string[]) => void): void {
  shell.onQuit(() => {
    const { status, sessions } = daemon.snapshot();
    // Without a connection, nobody knows what runs, and nothing could be stopped.
    const atWork = status.type === "connected" ? sessions.filter(isAtWork) : [];
    if (atWork.length === 0) {
      void shell.quit();
    } else {
      ask(atWork.map(({ id }) => id));
      void shell.show();
    }
  });
}
