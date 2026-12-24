import { useId, useState } from "react";
import type {
  Approval,
  OpenRequest,
  QuestionAnswer,
  Reply,
  Request,
  SessionInfo,
} from "../daemon/api";
import { messageOf, RefusedError } from "../daemon/connection";
import { age, agentName, requestId } from "../sessions";
import { useNow } from "../use-now";
import { ApprovalForm } from "./approval-form";
import { CardHead } from "./card-head";
import { QuestionForm } from "./question-form";

interface Props {
  session: SessionInfo;
  /** What the agent needs an answer to. */
  open: OpenRequest;
  /** False if it no longer does. */
  isOpen: boolean;
  request(request: Request): Promise<Reply>;
  /** Opens the session's chat. Left out in that chat itself, where the card names no session. */
  onOpen?(session: string): void;
}

export function RequestCard({ session, open, isOpen, request, onOpen }: Props) {
  const now = useNow();
  const heading = useId();
  const [isSent, setSent] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  async function send(answer: Request) {
    setSent(true);
    setProblem(null);
    try {
      await request(answer);
    } catch (error) {
      setProblem(messageOf(error));
      // Someone else was first, so there is nothing left to answer.
      setSent(error instanceof RefusedError && error.code === "already_resolved");
    }
  }

  const address = { session: session.id, request: requestId(open) };
  const choose = (option: number) => send({ type: "choose_option", data: { ...address, option } });
  const answer = (answers: QuestionAnswer[]) =>
    send({ type: "answer_questions", data: { ...address, answers } });
  const isOff = isSent || !isOpen;
  // Has a fixed place, because a card that grows would push others under the pointer.
  const outcome = isSent ? "Answered" : "No longer needs an answer";
  const isApproval = open.type === "approval";
  const needs = isApproval ? "needs your approval" : "has a question";

  return (
    <section
      aria-labelledby={heading}
      className={`flex flex-col gap-3.5 rounded-xl border bg-card px-5 pt-4.5 pb-5 ${onOpen || isOff ? "border-line" : "border-waiting"}`}
    >
      {onOpen ? (
        <CardHead
          id={heading}
          session={session}
          status={isOff ? outcome : age(session.changed_at, now)}
          onOpen={onOpen}
        />
      ) : (
        <div className="flex items-center gap-2">
          <h2 id={heading} className={`font-semibold text-base ${isOff ? "" : "text-waiting"}`}>
            {agentName(session.agent)} {needs}
          </h2>
          <span className="ml-auto flex-none text-[13px] text-soft">{isOff && outcome}</span>
        </div>
      )}
      {open.type === "approval" ? (
        <ApprovalForm approval={open.data as Approval} isOff={isOff} onChoose={choose} />
      ) : (
        <QuestionForm questions={open.data.questions} isOff={isOff} onAnswer={answer} />
      )}
      {problem && (
        <p role="alert" className="text-problem">
          {problem}
        </p>
      )}
    </section>
  );
}
