import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { PageActivity } from "@/components/PageActivity";
import { request, type WorkspaceState } from "@/lib/api";
import { hasUnsavedSettings, Settings } from "./Settings";

const state = vi.hoisted(() => ({
  connected: true,
  info: { defaultInstallRoot: "D:/Apps", hardware: { arch: "arm64", memoryGb: 16, gpus: [{ name: "GPU", vramMb: 1024 }] } },
  snapshot: {
    settings: {
      limitKib: 1,
      connections: 4,
      maxConcurrentDownloads: 1,
      watchIntervalMs: 3600000,
      watchAssetMode: 0,
      network: { mirrors: [], proxyMode: "direct", proxyUrl: "" },
      watchAssetPattern: "",
    },
  },
}));

vi.mock("@/lib/api", () => ({
  useWorkspaceSelector: (select: (s: WorkspaceState) => unknown) =>
    select(state as unknown as WorkspaceState),
  refreshInstalledApps: vi.fn(),
  request: vi.fn().mockResolvedValue(null),
  notify: vi.fn(),
}));

afterEach(() => {
  cleanup();
  state.snapshot.settings = { ...state.snapshot.settings, limitKib: 1 };
  vi.clearAllMocks();
});

it("切换代理再恢复时取消未保存提示", async () => {
  render(<Settings />);
  const proxy = document.getElementById("proxy-mode")!;
  fireEvent.click(proxy);
  fireEvent.click(await screen.findByRole("option", { name: "跟随系统代理" }));
  expect(hasUnsavedSettings()).toBe(true);
  fireEvent.click(proxy);
  fireEvent.click(await screen.findByRole("option", { name: "不使用代理" }));
  expect(hasUnsavedSettings()).toBe(false);
});

it("最低限速不重复提交，保存失败恢复旧值", async () => {
  render(<Settings />);
  const input = document.getElementById("speed-limit") as HTMLInputElement;
  fireEvent.blur(input);
  expect(request).not.toHaveBeenCalledWith("saveSettings", expect.anything());
  vi.mocked(request).mockRejectedValueOnce(new Error("保存失败"));
  fireEvent.change(input, { target: { value: "2" } });
  fireEvent.blur(input);
  await waitFor(() => expect(input.value).toBe("0.001024"));
});

it("保存期间到达的设置在保存结束后同步", async () => {
  const { rerender } = render(<PageActivity.Provider value={true}><Settings /></PageActivity.Provider>);
  const input = document.getElementById("speed-limit") as HTMLInputElement;
  let finish!: () => void;
  vi.mocked(request).mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
  fireEvent.change(input, { target: { value: "2" } });
  fireEvent.blur(input);
  await waitFor(() => expect(request).toHaveBeenCalledWith("saveSettings", expect.anything()));
  state.snapshot.settings = { ...state.snapshot.settings, limitKib: 1000 };
  rerender(<PageActivity.Provider value={false}><Settings /></PageActivity.Provider>);
  expect(input.value).toBe("2");
  await act(async () => finish());
  expect((document.getElementById("speed-limit") as HTMLInputElement).value).toBe("1.024");
});

it.each([
  ["connections", "1（不分段）", "connections", 1],
  ["max-concurrent-downloads", "3 个任务", "maxConcurrentDownloads", 3],
  ["check-interval", "6 小时", "watchIntervalMs", 21600000],
  ["asset-mode", "不下载附件", "watchAssetMode", 2],
] as const)("选择 %s 后以数值提交", async (id, name, key, value) => {
  render(<Settings />);
  fireEvent.click(document.getElementById(id)!);
  fireEvent.click(await screen.findByRole("option", { name }));
  await waitFor(() => expect(request).toHaveBeenCalledWith("saveSettings", {
    settings: expect.objectContaining({ [key]: value }),
  }));
});

it("商店与安装可搜索硬件，选择目录保留快捷方式默认值", async () => {
  render(<Settings />);
  fireEvent.click(screen.getByRole("tab", { name: "商店与安装" }));
  expect(screen.getByText("D:/Apps")).toBeTruthy();
  vi.mocked(request).mockResolvedValueOnce("E:/Portable");
  fireEvent.click(screen.getByText("选择目录"));
  await waitFor(() => expect(request).toHaveBeenCalledWith("saveSettings", {
    settings: expect.objectContaining({ store: expect.objectContaining({ installRoot: "E:/Portable", createDesktopShortcut: true }) }),
  }));
  fireEvent.change(screen.getByLabelText("搜索设置"), { target: { value: "显存" } });
  expect(screen.getByText("GPU · 显存 1024 MB")).toBeTruthy();
  expect(screen.queryByText("选择目录")).toBeNull();
});

it("主题与缩放只保存在本机", async () => {
  render(<Settings />);
  for (const [id, name] of [["theme-mode", "深色"], ["ui-zoom", "125%"]]) {
    const button = document.getElementById(id)!;
    fireEvent.click(button);
    fireEvent.click(await screen.findByRole("option", { name }));
    expect(button.textContent).toBe(name);
  }
  expect(document.documentElement.style.zoom).toBe("1.25");
  expect(document.documentElement.classList.contains("dark")).toBe(true);
  expect(request).not.toHaveBeenCalledWith("saveSettings", expect.anything());
});
