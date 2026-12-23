/** The program around the page. This is the only file that knows it is Tauri. */

import { Channel, invoke } from "@tauri-apps/api/core";
import type { Shell, Update } from "./daemon/connection";
import type { Quitting } from "./quit/quitting";

export const shell: Shell & Quitting = {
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
};
