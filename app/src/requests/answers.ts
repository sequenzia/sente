import type { Question, QuestionAnswer } from "../daemon/api";

/** What the user has entered for one question so far. */
export interface Draft {
  chosen: readonly string[];
  own: string;
}

export const EMPTY: Draft = { chosen: [], own: "" };

/** A single question where one click on a choice is the whole answer. */
export function isOneClick(questions: readonly Question[]): boolean {
  const [question] = questions;
  return questions.length === 1 && !!question && !question.multiple && question.choices.length > 0;
}

/** Picks a choice, or takes it back if several are allowed. */
export function pick(question: Question, draft: Draft, label: string): Draft {
  if (!question.multiple) {
    return { chosen: [label], own: "" };
  }
  const isChosen = draft.chosen.includes(label);
  const chosen = isChosen
    ? draft.chosen.filter((other) => other !== label)
    : [...draft.chosen, label];
  return { ...draft, chosen };
}

/** An own answer replaces the choice, unless several answers are allowed. */
export function write(question: Question, draft: Draft, own: string): Draft {
  return { chosen: question.multiple || own.trim() === "" ? draft.chosen : [], own };
}

/** Everything to send, or `null` while a question has no answer yet. */
export function collect(
  questions: readonly Question[],
  drafts: Readonly<Record<string, Draft>>,
): QuestionAnswer[] | null {
  const answers = questions.map(({ id, secret }) => {
    const { chosen, own } = drafts[id] ?? EMPTY;
    // Spaces can be part of a password.
    const written = secret ? own : own.trim();
    return { question: id, answers: written ? [...chosen, written] : [...chosen] };
  });
  return answers.every(({ answers }) => answers.length > 0) ? answers : null;
}
