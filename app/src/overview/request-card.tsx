import { useId, useState } from "react";
import type { Approval, QuestionAnswer, Reply, Request } from "../daemon/api";
import { messageOf, RefusedError } from "../daemon/connection";
import { ApprovalForm } from "../requests/approval-form";
import { QuestionForm } from "../requests/question-form";
import { age, agentName, place, repository, requestId, title } from "../sessions";
import { StateDot } from "../state-mark";
import { useNow } from "../use-now";
import type { Card } from "./cards";

interface Props {
  card: Card;
  request(request: Request): Promise<Reply>;
}

export function RequestCard({ card, request }: Props) {
  const { session, isOpen } = card;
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

  const address = { session: session.id, request: requestId(card.request) };
  const choose = (option: number) => send({ type: "choose_option", data: { ...address, option } });
  const answer = (answers: QuestionAnswer[]) =>
    send({ type: "answer_questions", data: { ...address, answers } });
  const isOff = isSent || !isOpen;
  // Has a fixed place, because a card that grows would push others under the pointer.
  const status = !isOff
    ? age(session.changed_at, now)
    : isSent
      ? "Answered"
      : "No longer needs an answer";

  return (
    <section
      aria-labelledby={heading}
      className="flex flex-col gap-3.5 rounded-xl border border-line bg-card px-5 pt-4.5 pb-5"
    >
      <div className="flex flex-col gap-0.5">
        <div className="flex items-center gap-2">
          <StateDot state={session.state} />
          <h2 id={heading} className="truncate font-semibold text-base">
            {title(session)}
          </h2>
          <span className="ml-auto flex-none text-[13px] text-soft">{status}</span>
        </div>
        <p className="truncate pl-4.5 text-[13px] text-soft">
          {agentName(session.agent)} in {repository(session)}, {place(session)}
        </p>
      </div>
      {card.request.type === "approval" ? (
        <ApprovalForm approval={card.request.data as Approval} isOff={isOff} onChoose={choose} />
      ) : (
        <QuestionForm questions={card.request.data.questions} isOff={isOff} onAnswer={answer} />
      )}
      {problem && (
        <p role="alert" className="text-problem">
          {problem}
        </p>
      )}
    </section>
  );
}
