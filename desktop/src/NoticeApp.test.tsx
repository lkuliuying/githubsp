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
