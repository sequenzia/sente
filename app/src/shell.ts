/** The program around the page. This is the only file that knows it is Tauri. */

import { Channel, invoke } from "@tauri-apps/api/core";
import type { Shell, Update } from "./daemon/connection";

export const shell: Shell = {
  async connect(onUpdate) {
    const updates = new Channel<Update>();
    updates.onmessage = onUpdate;
    await invoke("connect", { updates });
  },
  async send(message) {
    await invoke("send", { message });
  },
};
