import { expect, it } from "vitest";
import { downloadDraft, openRepository } from "./navigation";

it.each([
  [" owner/repo ", "https://github.com/owner/repo"],
  [" github.com/o/r ", "https://github.com/o/r"],
  ["WWW.GitHub.com/o/r", "https://WWW.GitHub.com/o/r"],
  ["  http://github.com/o/r", "http://github.com/o/r"],
  [" https://github.com/o/r ", "https://github.com/o/r"],
  [" a/b\nc/d ", "a/b\nc/d"],
])("保留合法前缀和多行输入 %s", (input, expected) => {
  openRepository(input, false);
  expect(downloadDraft.source).toBe(expected);
  expect(downloadDraft.autoload).toBe(false);
});
