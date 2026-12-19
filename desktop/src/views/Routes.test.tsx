import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { RouteCheck } from "./Routes";

vi.mock("@/lib/api", () => ({
  useWorkspaceSelector: () => ({
    connected: true,
    diagnosing: true,
    diagnostics: [
      { id: "a", name: "直连", checkedAt: 1, available: true, bytesPerSecond: 250 },
      {
        id: "b",
        name: "失败",
        checkedAt: 1,
        available: false,
        bytesPerSecond: 2000,
        error: "连接超时",
      },
      { id: "c", name: "镜像", checkedAt: 1, available: true, bytesPerSecond: 1000 },
      { id: "d", name: "候选", checkedAt: 0, available: false, bytesPerSecond: 0 },
    ],
  }),
}));

afterEach(cleanup);

it("只对可用线路排名，按峰值缩放并显示错误和待测状态", () => {
  render(<RouteCheck />);
  const cards = screen.getAllByRole("listitem");
  expect(within(cards[0]).getByText("镜像")).toBeTruthy();
  expect(screen.getByText("最快").closest("li")).toBe(cards[0]);
  expect(cards.map((card) => card.querySelector("i")?.style.transform)).toEqual([
    "scaleX(1)",
    "scaleX(0.25)",
    "scaleX(0)",
    "scaleX(0)",
  ]);
  expect(within(cards[2]).getByText("连接超时")).toBeTruthy();
  expect(cards[3].querySelector(".scanning")).toBeTruthy();
});
