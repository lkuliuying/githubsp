import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { PageActivity } from "@/components/PageActivity";
import { request, type WorkspaceState } from "@/lib/api";
import { hasUnsavedSettings, Settings } from "./Settings";

const state = vi.hoisted(() => ({
  connected: true,
  snapshot: {
    settings: {
      limitKib: 1,
      network: { mirrors: [], proxyMode: "direct", proxyUrl: "" },
      watchAssetPattern: "",
    },
  },
}));

vi.mock("@/lib/api", () => ({
  useWorkspaceSelector: (select: (s: WorkspaceState) => unknown) =>
    select(state as unknown as WorkspaceState),
  request: vi.fn().mockResolvedValue(null),
  notify: vi.fn(),
}));

afterEach(() => {
  cleanup();
  state.snapshot.settings = { ...state.snapshot.settings, limitKib: 1 };
  vi.clearAllMocks();
});

it("切换代理再恢复时取消未保存提示", () => {
  render(<Settings />);
  const proxy = document.getElementById("proxy-mode")!;
  fireEvent.change(proxy, { target: { value: "system" } });
  expect(hasUnsavedSettings()).toBe(true);
  fireEvent.change(proxy, { target: { value: "direct" } });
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
