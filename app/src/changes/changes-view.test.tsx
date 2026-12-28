import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import type { Change, ChangedFile, Changes } from "../daemon/api";
import { changedFile, changes, text } from "../testing";
import { ChangesView } from "./changes-view";
import { ChangedContent } from "./file-change";
import { bytes } from "./files";

const markup = (listed: Changes | null, problem: string | null = null) =>
  renderToStaticMarkup(
    <ChangesView
      session="a"
      listed={{ changes: listed, problem }}
      isShown
      isConnected
      request={() => new Promise(() => {})}
      onOutdated={() => {}}
    />,
  );

const content = (file: ChangedFile, change: Change) =>
  renderToStaticMarkup(<ChangedContent file={file} change={change} />);

const patch = (patch: string): Change => ({ type: "text", data: { patch } });

test("it starts with what is not committed, or with everything if there is none", () => {
  const files = { since_start: [changedFile("a.ts"), changedFile("src/b.ts")] };
  const open = markup(changes({ ...files, uncommitted: [changedFile("src/b.ts")] }));
  expect(open).toMatch(/aria-pressed="true"[^>]*>Not committed/);
  expect(text(open)).toContain("Not committed 1 Since the start 2 b.ts +1 src");
  expect(text(open)).not.toContain("a.ts");
  const committed = markup(changes(files));
  expect(committed).toMatch(/aria-pressed="true"[^>]*>Since the start/);
  expect(text(committed)).toContain("a.ts +1 Top folder b.ts +1 src");
});

test("commits are listed with everything since the start", () => {
  const commits = [{ id: "1", title: "Add a poem", at: Date.now() / 1000 - 120 }];
  const files = [changedFile("a.ts")];
  expect(text(markup(changes({ commits, since_start: files })))).toContain(
    "Commits Add a poem 2 min",
  );
  const open = markup(changes({ commits, since_start: files, uncommitted: files }));
  expect(text(open)).not.toContain("Add a poem");
});

test("each file says what happened to it", () => {
  const since_start = [
    changedFile("new.ts", { kind: { type: "added" }, lines: { added: 1200, removed: 0 } }),
    changedFile("gone.ts", { kind: { type: "deleted" }, lines: { added: 0, removed: 3 } }),
    changedFile("b/to.ts", { kind: { type: "renamed", data: { from: "a/from.ts" } } }),
    changedFile("x\u202e.png", { lines: null }),
  ];
  const shown = text(markup(changes({ since_start })));
  expect(shown).toContain(`new.ts +${(1200).toLocaleString()} Top folder New`);
  expect(shown).toContain("gone.ts −3 Top folder Deleted");
  expect(shown).toContain("to.ts +1 b Renamed");
  expect(shown).toContain("x\\u{202e}.png Top folder");
});

test("without files, it says why", () => {
  expect(text(markup(changes()))).toContain("No files have changed since this session started.");
  expect(text(markup(null))).toBe("Reading the changes…");
  expect(text(markup(null, "This is no repository."))).toBe("This is no repository.");
});

test("what is missing or could be from others is said", () => {
  const since_start = [changedFile("a.ts")];
  const shared = text(markup(changes({ since_start, shared: true })));
  expect(shared).toContain("changes that you or others made there are included");
  expect(text(markup(changes({ shared: true })))).not.toContain("others");
  const problems = ['error: open("b.ts"): Permission denied'];
  expect(text(markup(changes({ since_start, problems })))).toContain(
    'Git could not read everything: error: open("b.ts"): Permission denied',
  );
  // An older list is still of use.
  const late = text(markup(changes({ since_start }), "Git took too long"));
  expect(late).toContain("Git took too long");
  expect(late).toContain("a.ts");
});

test("changed lines have a sign, and not only a color", () => {
  const change = patch("@@ -3,2 +3,2 @@ fn main() {\n a\n-<b>\n+c\n\\ No newline at end of file\n");
  expect(text(content(changedFile("a.ts"), change))).toBe(
    "2 lines not changed fn main() { 3 3 a 4 − <b> 4 + c (no line break at the end)",
  );
});

test("a change without lines is explained", () => {
  const note = (kind: ChangedFile["kind"], change: Change) =>
    text(content(changedFile("a", { kind }), change));
  expect(note({ type: "added" }, patch(""))).toBe("The file is empty.");
  expect(note({ type: "changed" }, patch(""))).toBe("Only the file's permissions have changed.");
  const renamed = { type: "renamed", data: { from: "old\nname" } } as const;
  expect(note(renamed, patch(""))).toBe("Renamed from old\\nname Its content is the same.");
  expect(note({ type: "changed" }, { type: "too_large" })).toContain("too large");
  const binary = (before: number | null, after: number | null): Change => ({
    type: "binary",
    data: { before, after },
  });
  expect(note({ type: "added" }, binary(null, 1))).toContain("It has 1 byte.");
  expect(note({ type: "deleted" }, binary(20, null))).toContain("It had 20 bytes.");
  expect(note({ type: "changed" }, binary(20, 30))).toContain(
    "It had 20 bytes, and now has 30 bytes.",
  );
});

test("sizes are short", () => {
  const point = (1.5).toLocaleString();
  expect([0, 999, 1000, 1500, 999_960, 4_100_000].map(bytes)).toEqual([
    "0 bytes",
    "999 bytes",
    "1 KB",
    `${point} KB`,
    "1 MB",
    `${(4.1).toLocaleString()} MB`,
  ]);
});
