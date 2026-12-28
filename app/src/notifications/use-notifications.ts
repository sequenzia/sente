import { useEffect, useState } from "react";
import type { Daemon } from "../daemon/connection";
import { type Notifications, Notifier, type Permission } from "./notifier";

/** Tells the user what happens in other sessions, and returns whether the system lets it. */
export function useNotifications(daemon: Daemon, shell: Notifications): Permission | null {
  const [permission, setPermission] = useState<Permission | null>(null);
  useEffect(() => {
    const notifier = new Notifier(daemon, shell, () => document.hasFocus(), setPermission);
    const stop = notifier.start();
    const onFocus = () => notifier.focused();
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
      stop();
    };
  }, [daemon, shell]);
  return permission;
}
