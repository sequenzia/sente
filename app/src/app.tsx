import { useSyncExternalStore } from "react";
import { Button } from "./button";
import type { Daemon, Status } from "./daemon/connection";
import { Overview } from "./overview/overview";
import { PlanUsage } from "./plan-usage";

export function App({ daemon }: { daemon: Daemon }) {
  const { status, sessions, usage } = useSyncExternalStore(daemon.subscribe, daemon.snapshot);
  const isEmpty = sessions.length === 0;
  return (
    <div className="flex h-screen flex-col">
      <header className="flex flex-none flex-wrap items-center gap-x-6 gap-y-3 border-line border-b px-6 py-3">
        <Wordmark />
        <PlanUsage usage={usage} />
      </header>
      {status.type !== "connected" && (
        <Connection status={status} onRetry={() => daemon.connect()} />
      )}
      {(status.type === "connected" || !isEmpty) && (
        // Dimmed while it can be out of date.
        <div className={`flex min-h-0 flex-1 ${status.type === "failed" ? "opacity-50" : ""}`}>
          <Overview sessions={sessions} request={(request) => daemon.request(request)} />
        </div>
      )}
    </div>
  );
}

function Wordmark() {
  return (
    <div className="flex items-center gap-2 font-semibold text-base">
      <svg width="26" height="16" viewBox="0 0 26 16" aria-hidden="true">
        <circle cx="17.5" cy="8" r="6.75" fill="none" stroke="currentColor" strokeWidth="1.5" />
        <circle cx="8" cy="8" r="7.5" fill="currentColor" />
      </svg>
      Sente
    </div>
  );
}

function Connection({ status, onRetry }: { status: Status; onRetry(): void }) {
  if (status.type !== "failed") {
    return (
      <p role="status" className="flex-none px-6 py-3 text-soft">
        Connecting…
      </p>
    );
  }
  return (
    <div
      role="alert"
      className="flex flex-none items-center gap-4 border-line border-b bg-card px-6 py-3"
    >
      <p className="min-w-0 flex-1 wrap-anywhere">
        <span className="font-semibold text-problem">Sente isn't connected. </span>
        {status.message}
      </p>
      <Button onClick={onRetry}>Try again</Button>
    </div>
  );
}
