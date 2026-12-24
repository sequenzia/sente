import { memo } from "react";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";

const PLUGINS = [remarkGfm, keepLines];

const PARTS: Components = {
  a: ({ href, children }) => <Link address={href}>{children}</Link>,
  // Loading an image would tell its server that this reply was read.
  img: ({ src, alt }) => (
    <Link address={typeof src === "string" ? src : undefined}>{alt || "Image"}</Link>
  ),
  table: ({ children }) => (
    <div className="overflow-x-auto">
      <table>{children}</table>
    </div>
  ),
};

/** Shows any HTML in it as plain text. */
export const Reply = memo(function Reply({ text }: { text: string }) {
  return (
    <div className="reply">
      <Markdown remarkPlugins={PLUGINS} components={PARTS}>
        {text}
      </Markdown>
    </div>
  );
});

interface LinkProps {
  address: string | undefined;
  children: React.ReactNode;
}

/** The window opens web pages in the browser. Agents also link to files, which it cannot open. */
function Link({ address, children }: LinkProps) {
  return address && /^https?:\/\//i.test(address) ? (
    <a href={address} title={address}>
      {children}
    </a>
  ) : (
    <span title={address}>{children}</span>
  );
}

/** A part of a parsed Markdown text. */
interface Part {
  type: string;
  value?: string;
  children?: Part[];
}

/** Shows line breaks where the agent wrote them. Markdown would turn single ones into spaces. */
function keepLines() {
  return function split(part: Part): void {
    part.children = part.children?.flatMap((child) => {
      split(child);
      const lines = child.type === "text" ? (child.value ?? "").split("\n") : [];
      return lines.length < 2
        ? child
        : lines.flatMap((value, line) => [
            ...(line > 0 ? [{ type: "break" }] : []),
            { type: "text", value },
          ]);
    });
  };
}
