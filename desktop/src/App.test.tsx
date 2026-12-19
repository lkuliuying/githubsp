import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { refreshStore, resetWorkspaceForTests } from "./lib/api";
import { App } from "./App";
import { DropOverlay } from "./components/DropOverlay";
import { SpeedLimitPopover } from "./components/SpeedLimitPopover";
import type { Settings } from "./lib/model";

const unlisten = vi.fn();
const native = {
  listen: vi.fn(async (_name: string, _handle: (event: { payload: boolean }) => void) => unlisten),
  onFocusChanged: vi.fn().mockResolvedValue(() => {}),
  isMaximized: vi.fn<() => Promise<boolean>>().mockResolvedValue(true),
};

vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true, invoke: vi.fn().mockResolvedValue(undefined) }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => native }));
vi.mock("./lib/api", async (importOriginal) => ({
  ...await importOriginal<typeof import("./lib/api")>(),
  connect: vi.fn(),
}));
vi.mock("./components/DropOverlay", () => ({ DropOverlay: vi.fn(() => null) }));

afterEach(async () => {
  cleanup();
  await Promise.resolve();
  vi.clearAllMocks();
  resetWorkspaceForTests();
});

it("商店排在队列前，任意页面可启动或暂缓向导", async () => {
  vi.mocked(invoke).mockResolvedValueOnce({ installJobs: [
    { stage: "ready_to_launch", taskId: "a", updatedAt: 1, displayName: "聊天工具" },
    { stage: "ready_to_launch", taskId: "b", updatedAt: 1, displayName: "办公工具" },
  ], installedApps: [] });
  await refreshStore();
  const { container } = render(<App />);
  expect([...container.querySelectorAll(".nav-item")].map(el => el.textContent))
    .toEqual(["发现商店", "下载队列", "新建下载", "我的软件", "设置"]);
  fireEvent.click(screen.getByText("暂不"));
  expect(screen.getByText(/办公工具/)).toBeTruthy();
  await act(async () => fireEvent.click(screen.getByText("启动安装向导")));
  expect(invoke).toHaveBeenCalledWith("dispatch", { request: { type: "launchInstaller", taskId: "b" } });
});

it("窗口按钮调用 window_control，最大化状态变化只刷新按钮", async () => {
  const { unmount } = render(<App />);
  const restore = await screen.findByRole("button", { name: "还原" });
  expect(native.listen).toHaveBeenCalledExactlyOnceWith("window-maximized", expect.any(Function));
  const sync = native.listen.mock.calls[0][1];
  vi.mocked(DropOverlay).mockClear();
  fireEvent.click(screen.getByRole("button", { name: "最小化" }));
  fireEvent.click(restore);
  act(() => sync({ payload: false }));
  fireEvent.click(screen.getByRole("button", { name: "最大化" }));
  act(() => sync({ payload: true }));
  expect(screen.getByRole("button", { name: "还原" })).toBeTruthy();
  expect(vi.mocked(invoke).mock.calls).toEqual([
    ["window_control", { action: "minimize" }],
    ["window_control", { action: "toggle_maximize" }],
    ["window_control", { action: "toggle_maximize" }],
  ]);
  expect(native.isMaximized).toHaveBeenCalledTimes(1);
  expect(DropOverlay).not.toHaveBeenCalled();
  unmount();
  await Promise.resolve();
  expect(unlisten).toHaveBeenCalledTimes(1);
});

it("仅拦截标题栏和品牌区可拖拽位置的左键双击", async () => {
  const { container } = render(<App />);
  await screen.findByRole("button", { name: "还原" });
  const title = container.querySelector(".titlebar")!;
  const slot = container.querySelector<HTMLElement>("#page-header-slot")!;
  render(<SpeedLimitPopover settings={{ limitKib: 0 } as Settings} />, { container: slot });
  fireEvent.click(screen.getByTitle("调整下载限速"));
  const button = document.createElement("button");
  const input = document.createElement("input");
  const text = document.createElement("span");
  slot.append(button, input, text);
  const bubble = vi.fn();
  container.addEventListener("mousedown", bubble);
  const double = { button: 0, detail: 2 };
  for (const target of [title, text, container.querySelector(".sidebar-brand")!, container.querySelector(".sidebar-brand img")!]) {
    expect(fireEvent.mouseDown(target, double)).toBe(false);
    expect(invoke).toHaveBeenCalledExactlyOnceWith("window_control", { action: "toggle_maximize" });
    vi.mocked(invoke).mockClear();
  }
  expect(bubble).not.toHaveBeenCalled();
  for (const target of [button, input, container.querySelector(".window-tools")!, slot.querySelector(".limit-popover")!,
    screen.getByRole("dialog", { name: "下载限速" })]) {
    expect(fireEvent.mouseDown(target, double)).toBe(true);
  }
  fireEvent.mouseDown(title, { detail: 1 });
  fireEvent.mouseDown(title, { button: 2, detail: 2 });
  expect(bubble).toHaveBeenCalledTimes(7);
  expect(invoke).not.toHaveBeenCalled();
});

it("初始查询晚于最大化事件返回时保留最新状态", async () => {
  let resolve!: (value: boolean) => void;
  native.isMaximized.mockReturnValueOnce(new Promise(done => { resolve = done; }));
  await act(async () => { render(<App />); });
  expect(native.isMaximized).toHaveBeenCalledTimes(1);
  act(() => native.listen.mock.calls[0][1]({ payload: true }));
  await act(async () => resolve(false));
  expect(screen.getByRole("button", { name: "还原" })).toBeTruthy();
});
