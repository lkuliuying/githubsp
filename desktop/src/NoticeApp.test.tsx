import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { NoticeApp } from "./NoticeApp";
import { acceptSnapshot, notify, request, resetWorkspaceForTests } from "./lib/api";
import type { Snapshot } from "./lib/model";

vi.mock("./lib/api", async (importOriginal) => ({
  ...await importOriginal<typeof import("./lib/api")>(),
  connect: vi.fn(),
  request: vi.fn().mockResolvedValue(null),
}));

afterEach(() => {
  cleanup();
  resetWorkspaceForTests();
  vi.useRealTimers();
  vi.clearAllMocks();
  document.documentElement.classList.remove("reduce-motion");
});

function push(revision: number, id?: string) {
  act(() => acceptSnapshot({
    revision,
    settings: { reduceMotion: true },
    notices: id ? [{ id, message: id, kind: "download_completed", createdAt: revision }] : [],
  } as Snapshot));
}

it("新提醒解除暂停并清除旧错误，清空时立即隐藏", () => {
  vi.useFakeTimers();
  push(1, "first");
  const { container } = render(<NoticeApp />);
  expect(document.documentElement.classList.contains("reduce-motion")).toBe(true);
  fireEvent.mouseEnter(container.firstChild!);
  act(() => notify("旧错误", "error"));
  expect(screen.getByText("旧错误")).toBeTruthy();
  act(() => vi.advanceTimersByTime(8000));
  expect(request).not.toHaveBeenCalled();
  push(2, "next");
  expect(screen.queryByText("旧错误")).toBeNull();
  act(() => vi.advanceTimersByTime(8000));
  expect(request).toHaveBeenCalledExactlyOnceWith("hideNotice");
  push(3);
  expect(request).toHaveBeenCalledTimes(2);
  act(() => vi.advanceTimersByTime(8000));
  expect(request).toHaveBeenCalledTimes(2);
});

it("悬停和聚焦同时暂停，离开后只消耗剩余时间", () => {
  vi.useFakeTimers();
  push(1, "timer");
  const { container } = render(<NoticeApp />);
  const card = container.firstChild!;
  const timer = container.querySelector(".desktop-notice-timer");
  const close = screen.getByRole("button", { name: "关闭提醒" });
  act(() => vi.advanceTimersByTime(3100));
  fireEvent.mouseEnter(card);
  fireEvent.focus(close);
  fireEvent.mouseLeave(card);
  act(() => vi.advanceTimersByTime(10000));
  expect(timer?.classList.contains("is-paused")).toBe(true);
  fireEvent.blur(close);
  expect(container.querySelector(".desktop-notice-timer")).toBe(timer);
  act(() => vi.advanceTimersByTime(4899));
  expect(request).not.toHaveBeenCalled();
  act(() => vi.advanceTimersByTime(1));
  expect(request).toHaveBeenCalledExactlyOnceWith("hideNotice");
});

it("点击关闭取消剩余计时", () => {
  vi.useFakeTimers();
  push(1, "close");
  render(<NoticeApp />);
  fireEvent.click(screen.getByRole("button", { name: "关闭提醒" }));
  expect(request).toHaveBeenCalledExactlyOnceWith("hideNotice");
  act(() => vi.advanceTimersByTime(9000));
  expect(request).toHaveBeenCalledTimes(1);
});
