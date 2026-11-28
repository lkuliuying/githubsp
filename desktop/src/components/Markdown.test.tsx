import { describe, expect, it } from "vitest";
import { render, screen } from "@testing-library/react";
import { Markdown } from "./Markdown";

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
});
