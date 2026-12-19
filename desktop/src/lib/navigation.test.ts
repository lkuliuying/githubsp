import { expect, it } from "vitest";
import { downloadDraft, openRepository } from "./navigation";

it("仅下载标记只影响本次导航，默认仍读取列表", () => {
  openRepository("demo/chat", true, true);
  expect(downloadDraft).toMatchObject({ autoload: true, latestOnly: true });
  openRepository("demo/chat");
  expect(downloadDraft).toMatchObject({ autoload: true, latestOnly: false });
});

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
