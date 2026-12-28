/** The program around the page. This is the only file that knows it is Tauri. */

import { Channel, invoke } from "@tauri-apps/api/core";
import type { Shell, Update } from "./daemon/connection";
import type { Notifications } from "./notifications/notifier";
import type { Quitting } from "./quit/quitting";
import type { TerminalInput, Terminals, TerminalUpdate } from "./terminal/link";

let lastTerminal = 0;

export const shell: Shell & Quitting & Terminals & Notifications = {
  async connect(onUpdate) {
    const updates = new Channel<Update>();
    updates.onmessage = onUpdate;
    await invoke("connect", { updates });
  },
  async send(message) {
    await invoke("send", { message });
  },
  onQuit(listener) {
    const asked = new Channel<null>();
    asked.onmessage = listener;
    void invoke("listen_for_quit", { asked });
  },
  async show() {
    await invoke("show_window");
  },
  async quit() {
    await invoke("quit");
  },
  permission() {
    return invoke("notification_permission", { ask: false });
  },
  askToNotify() {
    return invoke("notification_permission", { ask: true });
  },
  notify(notice) {
    void invoke("notify", { ...notice });
  },
  withdraw(session) {
    void invoke("withdraw_notification", { session });
  },
  onNoticeClick(listener) {
    const clicks = new Channel<string>();
    clicks.onmessage = listener;
    void invoke("listen_for_clicks", { clicks });
  },
  openNotificationSettings() {
    void invoke("open_notification_settings");
  },
  showWaiting(count) {
    void invoke("show_waiting", { count });
  },
  copy(text) {
    void invoke("copy", { text });
  },
  openTerminal(session, screen, onUpdate) {
    lastTerminal += 1;
    const id = lastTerminal;
    let isOpen = true;
    const updates = new Channel<ArrayBuffer | TerminalUpdate>();
    updates.onmessage = (update) => {
      if (isOpen) {
        const isOutput = update instanceof ArrayBuffer;
        onUpdate(isOutput ? { type: "output", data: new Uint8Array(update) } : update);
      }
    };
    void invoke("open_terminal", { id, session, screen, updates });
    return {
      send(input: TerminalInput) {
        if (isOpen) {
          void invoke("send_to_terminal", { id, input });
        }
      },
      close() {
        isOpen = false;
        void invoke("close_terminal", { id });
      },
    };
  },
};
