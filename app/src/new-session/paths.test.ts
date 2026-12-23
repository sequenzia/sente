import { expect, test } from "vitest";
import type { Subfolder } from "../daemon/api";
import { inside, matching, split, typed } from "./paths";

const folders = ["ferry", "ferry-api", "Harbor", "old-harbor"].map(
  (name): Subfolder => ({
    name,
    folder: { host: "local", path: `/code/${name}` },
    is_repository: true,
  }),
);
const names = (folders: readonly Subfolder[]) => folders.map(({ name }) => name);

test("typed text is a folder and the start of a name", () => {
  expect(split("~/code/fer")).toEqual({ folder: "~/code/", name: "fer" });
  expect(split("~/code/")).toEqual({ folder: "~/code/", name: "" });
  expect(split("C:\\code\\fer")).toEqual({ folder: "C:\\code\\", name: "fer" });
  expect(split("code")).toEqual({ folder: "", name: "code" });
});

test("the root folder keeps its only slash", () => {
  expect(inside("/code")).toBe("/code/");
  expect(inside("/")).toBe("/");
});

test("names are found by any part of them, in upper or lower case", () => {
  expect(names(matching(folders, "HARB"))).toEqual(["Harbor", "old-harbor"]);
  expect(matching(folders, "")).toEqual(folders);
});

test("Enter takes the exact name, or the only match, and never guesses", () => {
  expect(typed(folders, "ferry")?.name).toBe("ferry");
  expect(typed(folders, "api")?.name).toBe("ferry-api");
  expect(typed(folders, "harbor")).toBeUndefined();
  expect(typed(folders, "nothing")).toBeUndefined();
});
