import { Activity, useState } from "react";
import { Button } from "./button";
import { ChangesView } from "./changes/changes-view";
import type { CommitDraft } from "./changes/steps";
import { useChanges } from "./changes/use-changes";
import { Chat } from "./chat/chat";
import { MoveDialog } from "./chat/move-dialog";
import type { Reply, Request, Screen, SessionInfo } from "./daemon/api";
import type { Chat as OpenChat } from "./daemon/connection";
import { type Segment, Segments } from "./segments";
import { SessionHeader } from "./session-header";
import type { Terminals } from "./terminal/link";
import { TerminalView } from "./terminal/terminal-view";

/** `agent` is where the user talks to the agent now, and `chat` what was said before it moved. */
type View = "agent" | "chat" | "changes";

interface Props {
  session: SessionInfo;
  chat: OpenChat;
  drafts: Map<string, string>;
  commitDrafts: Map<string, CommitDraft>;
  terminals: Terminals;
  isConnected: boolean;
  /** What the agent should know about its terminal, in case the chat moves there. */
  screen(): Screen;
  request(request: Request): Promise<Reply>;
}

/** The session that is open. Give it the session's ID as its key, because it keeps state about it. */
export function SessionView(props: Props) {
  const { session, chat, drafts, commitDrafts, terminals, isConnected, screen, request } = props;
  const [view, setView] = useState<View>("agent");
  const [isMoving, setMoving] = useState(false);
  const isShown = view === "changes";
  const { listed, watch } = useChanges({ session, isConnected, isShown, request });
  const isChat = session.interface === "chat";
  const hasChat = chat.log.items.some(({ type }) => type !== "note");
  // The user has just moved the chat, and wants to see its terminal.
  if (isMoving && !isChat) {
    setMoving(false);
    setView("agent");
  }

  const views: Segment<View>[] = [{ value: "agent", name: isChat ? "Chat" : "Terminal" }];
  if (!isChat && hasChat) {
    views.push({ value: "chat", name: "Chat" });
  }
  views.push({ value: "changes", name: "Changes", count: listed.value?.since_start.length });

  const chatView = <Chat session={session} chat={chat} drafts={drafts} request={request} />;
  return (
    <main className="flex min-w-0 flex-1 flex-col">
      <SessionHeader session={session}>
        <Segments label="View" segments={views} value={view} onChange={setView} />
        {isChat && (
          <Button isOff={session.worktree?.removed} onClick={() => setMoving(true)}>
            Open in terminal
          </Button>
        )}
      </SessionHeader>
      {/* Hidden instead of removed, so that it comes back as it was. */}
      {isChat && <Activity mode={view === "agent" ? "visible" : "hidden"}>{chatView}</Activity>}
      {!isChat && view === "chat" && chatView}
      {!isChat && view === "agent" && (
        <TerminalView
          session={session}
          terminals={terminals}
          isConnected={isConnected}
          request={request}
        />
      )}
      <Activity mode={isShown ? "visible" : "hidden"}>
        <ChangesView
          session={session}
          listed={listed}
          watch={watch}
          drafts={commitDrafts}
          isShown={isShown}
          isConnected={isConnected}
          request={request}
        />
      </Activity>
      {isMoving && (
        <MoveDialog
          session={session}
          hasDraft={!!drafts.get(session.id)?.trim()}
          screen={screen}
          request={request}
          onClose={() => setMoving(false)}
        />
      )}
    </main>
  );
}
