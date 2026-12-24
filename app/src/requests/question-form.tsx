import { type FormEvent, useId, useState } from "react";
import { Button } from "../button";
import type { Question, QuestionAnswer } from "../daemon/api";
import { collect, type Draft, EMPTY, isOneClick, pick, write } from "./answers";

interface Props {
  questions: readonly Question[];
  isOff: boolean;
  onAnswer(answers: QuestionAnswer[]): void;
}

export function QuestionForm({ questions, isOff, onAnswer }: Props) {
  const [drafts, setDrafts] = useState<Readonly<Record<string, Draft>>>({});
  const [isWriting, setWriting] = useState(false);
  const isQuick = isOneClick(questions);
  const answers = collect(questions, drafts);

  function submit(event: FormEvent) {
    event.preventDefault();
    if (answers && !isOff) {
      onAnswer(answers);
    }
  }

  function change(question: Question, draft: Draft, isFinal: boolean) {
    const next = { ...drafts, [question.id]: draft };
    setDrafts(next);
    const answers = isFinal && collect(questions, next);
    if (answers) {
      onAnswer(answers);
    }
  }

  const canWrite = (question: Question) =>
    question.choices.length === 0 || (question.free_text && (!isQuick || isWriting));
  // Not a flex column: WebKit counts a legend's height twice when its fieldset is a flex item.
  return (
    <form onSubmit={submit} className="space-y-4">
      {questions.map((question) => {
        const draft = drafts[question.id] ?? EMPTY;
        return (
          <fieldset key={question.id} className="flex w-full min-w-0 flex-col gap-2">
            <legend className="mb-3 w-full wrap-anywhere rounded-lg bg-waiting-ground px-3 py-2.5">
              {question.text}
            </legend>
            {question.choices.map((choice) => (
              <ChoiceButton
                key={choice.label}
                {...choice}
                isOff={isOff}
                isChosen={draft.chosen.includes(choice.label)}
                onClick={() => change(question, pick(question, draft, choice.label), isQuick)}
              />
            ))}
            {canWrite(question) && (
              <OwnAnswer
                question={question}
                value={draft.own}
                isOff={isOff}
                hasFocus={isWriting}
                onChange={(own) => change(question, write(question, draft, own), false)}
              />
            )}
          </fieldset>
        );
      })}
      {isQuick && !isWriting ? (
        questions[0]?.free_text && (
          <Button look="quiet" isOff={isOff} onClick={() => setWriting(true)}>
            Answer in your own words
          </Button>
        )
      ) : (
        <Button look="main" type="submit" isOff={isOff || !answers}>
          Answer
        </Button>
      )}
    </form>
  );
}

interface ChoiceProps {
  label: string;
  description: string;
  isOff: boolean;
  isChosen: boolean;
  onClick(): void;
}

function ChoiceButton({ label, description, isOff, isChosen, onClick }: ChoiceProps) {
  const look = isChosen
    ? "border-ink bg-ink text-ground"
    : `border-line ${isOff ? "opacity-50" : "hover:bg-raised"}`;
  return (
    <button
      type="button"
      aria-pressed={isChosen}
      aria-disabled={isOff || undefined}
      onClick={() => !isOff && onClick()}
      className={`rounded-lg border px-3.5 py-2 text-start ${look}`}
    >
      <span className="block font-medium">{label}</span>
      {description && <span className="block text-[13px] opacity-80">{description}</span>}
    </button>
  );
}

interface OwnAnswerProps {
  question: Question;
  value: string;
  isOff: boolean;
  hasFocus: boolean;
  onChange(value: string): void;
}

function OwnAnswer({ question, value, isOff, hasFocus, onChange }: OwnAnswerProps) {
  const id = useId();
  return (
    <div className="flex flex-col gap-1">
      {question.choices.length > 0 && (
        <label htmlFor={id} className="text-[13px] text-soft">
          Your own answer
        </label>
      )}
      <input
        id={id}
        aria-label={question.choices.length === 0 ? question.text : undefined}
        type={question.secret ? "password" : "text"}
        autoComplete="off"
        // biome-ignore lint/a11y/noAutofocus: the user has just asked for this field
        autoFocus={hasFocus}
        readOnly={isOff}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        className="h-9 w-full rounded-lg border border-line bg-ground px-3 read-only:opacity-50"
      />
    </div>
  );
}
