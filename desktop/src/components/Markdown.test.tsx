import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Markdown } from "./Markdown";
import { notify, request } from "@/lib/api";

vi.mock("@/lib/api", () => ({ notify: vi.fn(), request: vi.fn().mockResolvedValue(null) }));
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("Markdown component", () => {
  it("renders safe link buttons with title tooltip, guards empty hrefs, and replaces images", () => {
    render(
      <Markdown>
        {"[查看发布](https://github.com/lkuliuying/githubsp/releases)\n\n![演示](https://example.com/a.png)\n\n<script>alert(1)</script>"}
      </Markdown>,
    );
    const linkButton = screen.getByRole("button", { name: /查看发布/ });
    expect(linkButton.getAttribute("title")).toBe(
      "https://github.com/lkuliuying/githubsp/releases",
    );
    expect(screen.getByText("[图片：演示]")).toBeTruthy();
    expect(document.querySelector("script")).toBeNull();
  });
  it.each(["https://github.com/o/r", "https://GITHUB.COM:443/o/r"])("直接打开 GitHub HTTPS 地址 %s", async (url) => {
    render(<Markdown>{`[项目](${url})`}</Markdown>);
    fireEvent.click(screen.getByRole("button"));
    await waitFor(() => expect(request).toHaveBeenCalledWith("openLink", { url }));
  });

  it.each([
    "http://github.com/o/r",
    "https://example.com/o/r",
    "https://github.com.evil.com/o/r",
    "https://user@github.com/o/r",
    "https://github.com:8443/o/r",
  ])("外部链接只能复制 %s", async (href) => {
    render(<Markdown>{`[链接](${href})`}</Markdown>);
    fireEvent.click(screen.getByRole("button", { name: /复制外部链接/ }));
    await waitFor(() => expect(notify).toHaveBeenCalledWith("已复制外部链接（仅直接打开 GitHub 链接）", "success"));
    expect(request).toHaveBeenCalledExactlyOnceWith("copy", { text: href });
  });

  it("带反斜杠的链接不直接打开", async () => {
    render(<Markdown>{"[路径](https://github.com/o\\repo)"}</Markdown>);
    fireEvent.click(screen.getByRole("button"));
    await waitFor(() => expect(notify).toHaveBeenCalled());
    expect(request).not.toHaveBeenCalledWith("openLink", expect.anything());
  });

  it("危险协议、锚点和相对路径不执行，保留列表和表格", () => {
    render(<Markdown>{"[脚本](javascript:evil) [数据](data:text/plain,abc) [锚点](#here) [文件](./file)\n\n- 一\n  - 二\n\n1. 编号\n\n|A|B|\n|---|---|\n|1|2|"}</Markdown>);
    expect(screen.queryByRole("button")).toBeNull();
    expect(screen.getAllByRole("list")).toHaveLength(3);
    expect(screen.getByRole("table")).toBeTruthy();
  });
});
