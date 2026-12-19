import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { Snapshot } from "@/lib/model";
import { CommandPalette } from "./CommandPalette";
import { App } from "@/App";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { acceptSnapshot, refreshStore, resetWorkspaceForTests } from "@/lib/api";

vi.mock("@tauri-apps/api/core", () => ({ isTauri: vi.fn(() => false), invoke: vi.fn() }));

afterEach(() => {
  cleanup();
  resetWorkspaceForTests();
});

function toggle(metaKey = false) {
  fireEvent.keyDown(document, { key: "k", ctrlKey: !metaKey, metaKey });
}

const panel = () => screen.queryByRole("dialog", { name: "命令面板" });
const search = () => screen.getByRole("combobox", { name: "搜索或命令" });

it("Ctrl+K 打开，Meta+K 再次关闭，阻塞弹窗中不打断", async () => {
  const { rerender } = render(<><App /><div role="dialog" aria-modal="true" /></>);
  toggle();
  expect(panel()).toBeNull();
  rerender(<><App /></>);
  toggle();
  expect(document.activeElement).toBe(search());
  toggle(true);
  await waitFor(() => expect(panel()).toBeNull());
});

it("大小写和拼音过滤，方向键循环，回车执行", async () => {
  render(<App />);
  toggle();
  const input = search();
  fireEvent.change(input, { target: { value: "XiNJiaN" } });
  expect(screen.getAllByRole("option")).toHaveLength(2);
  fireEvent.keyDown(input, { key: "ArrowUp" });
  expect(input.getAttribute("aria-activedescendant")).toBe("command-1");
  fireEvent.keyDown(input, { key: "ArrowDown" });
  expect(input.getAttribute("aria-activedescendant")).toBe("command-0");
  fireEvent.change(input, { target: { value: "sOfTwAre" } });
  expect(screen.getAllByRole("option")).toHaveLength(1);
  fireEvent.keyDown(input, { key: "Enter" });
  await waitFor(() => expect(panel()).toBeNull());
  await waitFor(() => expect(document.querySelector(".nav-item.active")?.textContent).toContain("我的软件"));
});

it("Esc 和遮罩关闭后恢复原焦点", async () => {
  render(<App />);
  const trigger = screen.getByRole("button", { name: "搜索或命令" });
  trigger.focus();
  fireEvent.click(trigger);
  fireEvent.keyDown(search(), { key: "Escape" });
  await waitFor(() => expect(document.activeElement).toBe(trigger));
  toggle();
  fireEvent.click(panel()!);
  await waitFor(() => expect(panel()).toBeNull());
  expect(document.activeElement).toBe(trigger);
});

it("中文标签和卖点检索商店，回车定位到软件详情", async () => {
  const app = { id: "chat", name: "本地助手", repository: "example/chat", tagline: "离线聊天", tags: ["写作"],
    summary: "无需联网即可使用。", beginnerBadges: [], latestSnapshot: { tag: "v2" } };
  vi.mocked(isTauri).mockReturnValueOnce(true);
  vi.mocked(invoke).mockResolvedValueOnce({ index: { categories: [], collections: [], apps: [app] },
    hardware: { gpus: [] }, installedApps: [], installJobs: [] });
  await refreshStore();
  render(<App />);
  toggle();
  fireEvent.change(search(), { target: { value: "写作 聊天" } });
  expect(screen.getByRole("option", { name: "本地助手" })).toBeTruthy();
  fireEvent.keyDown(search(), { key: "Enter" });
  expect(await screen.findByText("无需联网即可使用。")).toBeTruthy();
});

it("检索关注仓库和未完成任务，排除已完成、已取消的文件", () => {
  acceptSnapshot({
    revision: 1,
    favorites: [{ repository: "Example/PowerTools" }],
    tasks: [
      { filename: "PowerTools-x64.zip", status: "paused" },
      { filename: "PowerTools-old.zip", status: "completed" },
      { filename: "PowerTools-other.zip", status: "cancelled" },
    ],
  } as Snapshot);
  render(<CommandPalette open reduced onClose={() => {}} />);
  fireEvent.change(search(), { target: { value: "powertools" } });
  expect(screen.getAllByRole("option").map(el => el.textContent)).toEqual([
    "Example/PowerTools", "PowerTools-x64.zip",
  ]);
});
