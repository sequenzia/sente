import { type ReactNode, useId } from "react";
import { Button, ButtonLink } from "../button";
import type { Step } from "./steps";
import type { Publishing } from "./use-steps";

interface Props {
  publishing: Publishing;
  /** There is nothing that a message could be about. */
  isEmpty: boolean;
  onPullRequest(): void;
}

/**
 * The steps from changed files to a pull request. All of them are always there, and their height does
 * not depend on their texts, so that no button moves away from the pointer.
 */
export function StepsPanel({ publishing, isEmpty, onPullRequest }: Props) {
  const { steps, server, message, isBusy, problem, write, commit, push, askAgain, forgive } =
    publishing;
  const { next, pullRequest } = steps;
  const id = useId();
  return (
    <section
      aria-label="Commit and push"
      className="relative flex flex-none flex-col gap-3 border-line border-t px-4 pt-3 pb-4"
    >
      {problem && (
        // Lies over the end of the file list, because making room for it would move the buttons.
        <div className="absolute inset-x-0 bottom-full flex flex-col items-start gap-1.5 border-line border-t bg-ground px-4 py-3">
          <p
            role="alert"
            className="wrap-anywhere max-h-44 w-full overflow-y-auto whitespace-pre-wrap text-[13px] text-problem"
          >
            {problem}
          </p>
          <Button look="quiet" onClick={forgive}>
            Hide
          </Button>
        </div>
      )}
      <form
        className="flex flex-col gap-1.5"
        onSubmit={(event) => {
          event.preventDefault();
          if (steps.commit.isPossible) {
            commit();
          }
        }}
      >
        <label htmlFor={id} className="text-[13px] text-soft">
          Commit message
        </label>
        <textarea
          id={id}
          rows={2}
          readOnly={isBusy || isEmpty}
          value={message}
          onChange={(event) => write(event.target.value)}
          className="w-full resize-none rounded-lg border border-line bg-card px-2.5 py-1.5 leading-5 read-only:opacity-50"
        />
        <Button
          type="submit"
          look={next === "commit" ? "main" : "plain"}
          isOff={!steps.commit.isPossible}
          isChosen={isBusy && next === "commit"}
        >
          {steps.commit.label}
        </Button>
        <p role="status" title={steps.commit.about} className="truncate text-[13px] text-soft">
          {steps.commit.about}
        </p>
      </form>
      <Row step={steps.push}>
        {server.type === "failed" ? (
          <Button onClick={askAgain}>Ask again</Button>
        ) : (
          <Button
            look={next === "push" ? "main" : "plain"}
            isOff={!steps.push.isPossible}
            isChosen={isBusy && next === "push"}
            onClick={push}
          >
            {steps.push.label}
          </Button>
        )}
      </Row>
      <Row step={pullRequest}>
        {pullRequest.open ? (
          <ButtonLink address={pullRequest.open.url}>Open in browser</ButtonLink>
        ) : pullRequest.isUnknown ? (
          <Button onClick={askAgain}>Ask again</Button>
        ) : (
          <Button
            look={next === "pull_request" ? "main" : "plain"}
            isOff={!pullRequest.isPossible}
            onClick={onPullRequest}
          >
            {pullRequest.label}
          </Button>
        )}
      </Row>
    </section>
  );
}

function Row({ step, children }: { step: Step; children: ReactNode }) {
  return (
    <div className="flex items-start gap-3 border-line border-t pt-3">
      <p
        role="status"
        title={step.about}
        className="wrap-anywhere line-clamp-3 h-[54px] min-w-0 flex-1 text-[13px] text-soft leading-[18px]"
      >
        {step.about}
      </p>
      <div className="flex-none">{children}</div>
    </div>
  );
}
