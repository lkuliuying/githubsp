import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { acceptSnapshot, navigate, resetWorkspaceForTests } from "@/lib/api";
import type { Snapshot, TaskStatus } from "@/lib/model";
import { Navigation } from "./Navigation";

afterEach(() => {
  cleanup();
  resetWorkspaceForTests();
});

it("品牌区可拖动，速率胶囊仅在运行或有速度时显示，点击进入队列", async () => {
  navigate("settings");
  const { container } = render(<Navigation reduced={false} onSearch={() => {}} />);
  expect(screen.getByText("GitHubSP").hasAttribute("data-tauri-drag-region")).toBe(true);
  const activity = () => container.querySelector(".sidebar-activity");
  expect(activity()).toBeNull();
  const push = (revision: number, status: TaskStatus, speed: number) =>
    act(() => acceptSnapshot({
      revision, favorites: [] as Snapshot["favorites"],
      tasks: [{ status, speed }, { status: "waiting_network", speed: 0 }],
    } as Snapshot));
  push(1, "probing", 0);
  expect(activity()?.textContent).toContain("1 个进行中");
  push(2, "downloading", 2048);
  expect(screen.getByText("2 KB/s").querySelector(".rolling-number")).toBeNull();
  fireEvent.click(activity()!);
  expect(container.querySelector('[aria-current="page"]')?.getAttribute("data-view")).toBe("queue");
  push(3, "paused", 1024);
  expect(activity()?.textContent).toContain("1 KB/s");
  push(4, "paused", 0);
  await waitFor(() => expect(activity()).toBeNull());
});
