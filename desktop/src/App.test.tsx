import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { App } from "./App";
import { DropOverlay } from "./components/DropOverlay";

const unlisten = vi.fn();
const native = {
  listen: vi.fn(async (_name: string, _handle: (event: { payload: boolean }) => void) => unlisten),
  onFocusChanged: vi.fn().mockResolvedValue(() => {}),
  isMaximized: vi.fn<() => Promise<boolean>>().mockResolvedValue(true),
  minimize: vi.fn().mockResolvedValue(undefined),
  toggleMaximize: vi.fn().mockResolvedValue(undefined),
};

vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => native }));
vi.mock("./lib/api", async (importOriginal) => ({
  ...await importOriginal<typeof import("./lib/api")>(),
  connect: vi.fn(),
}));
vi.mock("./components/DropOverlay", () => ({ DropOverlay: vi.fn(() => null) }));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

it("窗口按钮直调原生方法，最大化状态变化只刷新按钮", async () => {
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
  expect(native.minimize).toHaveBeenCalledTimes(1);
  expect(native.toggleMaximize).toHaveBeenCalledTimes(2);
  expect(native.isMaximized).toHaveBeenCalledTimes(1);
  expect(DropOverlay).not.toHaveBeenCalled();
  unmount();
  await Promise.resolve();
  expect(unlisten).toHaveBeenCalledTimes(1);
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
