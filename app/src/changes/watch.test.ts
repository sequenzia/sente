import { beforeEach, expect, test, vi } from "vitest";
import type { Changes } from "../daemon/api";
import { RefusedError } from "../daemon/connection";
import { changes } from "../testing";
import { isSameState } from "./use-changes";
import { type Known, Watch } from "./watch";

let answers: { resolve(changes: Changes): void; reject(error: Error): void }[];
let listed: Known<Changes>[];
let watch: Watch<Changes>;

beforeEach(() => {
  answers = [];
  listed = [];
  const ask = () =>
    new Promise<Changes>((resolve, reject) => {
      answers.push({ resolve, reject });
    });
  watch = new Watch(ask, isSameState, (next) => listed.push(next));
});

async function answer(next: Changes | Error): Promise<void> {
  const waiting = answers.at(-1);
  if (next instanceof Error) {
    waiting?.reject(next);
  } else {
    waiting?.resolve(next);
  }
  await new Promise((done) => setTimeout(done));
}

test("only one question is open, and another one follows if it is too old", async () => {
  watch.refresh();
  watch.refresh();
  watch.refresh();
  expect(answers).toHaveLength(1);
  await answer(changes({ snapshot: "1" }));
  expect(answers).toHaveLength(2);
  await answer(changes({ snapshot: "2" }));
  expect(answers).toHaveLength(2);
  expect(listed.map(({ value }) => value?.snapshot)).toEqual(["1", "2"]);
  watch.refresh();
  expect(answers).toHaveLength(3);
});

test("nothing is drawn again if nothing has changed", async () => {
  const onListed = vi.fn();
  const same = [{}, {}, { branch: "other" }, { branch: "other", problems: ["x"] }];
  const ask = async () => changes({ snapshot: "1", ...same.shift() });
  const watch = new Watch(ask, isSameState, onListed);
  await watch.refresh();
  await watch.refresh();
  expect(onListed).toHaveBeenCalledTimes(1);
  await watch.refresh();
  await watch.refresh();
  expect(onListed).toHaveBeenCalledTimes(3);
});

test("a refusal is shown above what was listed before, until it works again", async () => {
  watch.refresh();
  await answer(changes({ snapshot: "1" }));
  for (let count = 0; count < 2; count += 1) {
    watch.refresh();
    await answer(new RefusedError("failed", "Git took too long"));
  }
  watch.refresh();
  await answer(changes({ snapshot: "1" }));
  expect(listed.map(({ value, problem }) => [value?.snapshot, problem])).toEqual([
    ["1", null],
    ["1", "Git took too long"],
    ["1", null],
  ]);
});

test("a lost connection changes nothing, and it can ask again", async () => {
  watch.refresh();
  await answer(new Error("The connection was lost"));
  expect(listed).toEqual([]);
  watch.refresh();
  expect(answers).toHaveLength(2);
});

test("an answer that is older than what it was told does not count", async () => {
  watch.refresh();
  watch.tell(changes({ snapshot: "after the commit" }));
  await answer(changes({ snapshot: "before the commit" }));
  expect(answers).toHaveLength(2);
  await answer(changes({ snapshot: "after the commit" }));
  expect(listed.map(({ value }) => value?.snapshot)).toEqual(["after the commit"]);

  watch.refresh();
  watch.tell(changes({ snapshot: "next" }));
  await answer(new RefusedError("failed", "too late"));
  expect(listed.at(-1)).toEqual({ value: changes({ snapshot: "next" }), problem: null });
});

test("asking again ends with the newest answer, also if an older one is on its way", async () => {
  watch.refresh();
  let known: string | undefined;
  const again = watch.refresh().then(() => {
    known = watch.known.value?.snapshot;
  });
  await answer(changes({ snapshot: "1" }));
  expect(known).toBeUndefined();
  await answer(changes({ snapshot: "2" }));
  await again;
  expect(known).toBe("2");
});
