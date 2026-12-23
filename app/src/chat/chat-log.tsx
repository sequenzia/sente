import { memo } from "react";
import { Label } from "../requests/approval-form";
import type { Item } from "./log";
import { Reply } from "./reply";
import { ToolList } from "./tool-list";

interface Props {
  items: readonly Item[];
  folder: string;
  isWaiting: boolean;
  onRead(): void;
}

export const ChatLog = memo(function ChatLog({ items, ...props }: Props) {
  return items.map((item) => <Entry key={item.key} item={item} {...props} />);
});

interface EntryProps extends Omit<Props, "items"> {
  item: Item;
}

const Entry = memo(function Entry({ item, ...props }: EntryProps) {
  switch (item.type) {
    case "prompt":
      return (
        <div className="flex max-w-[82%] flex-col items-end gap-1 self-end">
          <p className="whitespace-pre-wrap wrap-anywhere rounded-[14px] bg-raised px-4 py-2.5">
            {item.text}
          </p>
          {item.origin && <span className="text-[13px] text-soft">Sent {item.origin}</span>}
        </div>
      );
    case "reply":
      return <Reply text={item.text} />;
    case "tools":
      return <ToolList tools={item.tools} {...props} />;
    case "answer":
      return <Answer item={item} />;
    case "note":
      return (
        <p
          className={`whitespace-pre-wrap wrap-anywhere text-[13px] ${item.isProblem ? "text-problem" : "text-soft"}`}
        >
          {item.text}
        </p>
      );
  }
});

function Answer({ item }: { item: Item & { type: "answer" } }) {
  const { about, isCode, answer, origin } = item;
  return (
    <div className="border-line border-l-2 pl-3 text-[13px]">
      <p className={`line-clamp-2 wrap-anywhere text-soft ${isCode ? "font-mono" : ""}`}>{about}</p>
      <p className="wrap-anywhere">
        {answer === null ? "Not answered" : <Label text={answer} />}
        {origin && <span className="text-soft">, {origin}</span>}
      </p>
    </div>
  );
}
