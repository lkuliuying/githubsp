import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { request } from "@/lib/api";
import { UpdateFeed } from "./Updates";

const state = vi.hoisted(() => ({
  connected: true,
  storeData: { index: { apps: [{ repository: "OWNER/Repo", latestSnapshot: { tag: "v1", summaryZh: "优化了启动速度。" } }] } },
  snapshot: { favorites: [] as { repository: string }[], watchState: { repositories: {} } },
}));

vi.mock("@/lib/api", () => ({
  useWorkspaceSelector: (select: (s: typeof state) => unknown) => select(state),
  blockNavigation: () => () => {},
  request: vi.fn(),
  notify: vi.fn(),
}));

const event = {
  id: 1,
  repository: "owner/repo",
  release: { tag: "v1" },
  downloadedTasks: [],
  discoveredAt: 1,
};

afterEach(() => {
  cleanup();
  state.snapshot.favorites = [];
  vi.resetAllMocks();
});

it("筛选没有匹配项仍可继续读取旧动态", async () => {
  vi.mocked(request)
    .mockResolvedValueOnce({ events: [event], hasMore: true, nextCursor: "older" })
    .mockResolvedValueOnce({ events: [{ ...event, id: 2, repository: "other/repo" }] });
  render(<UpdateFeed active />);
  await screen.findByText("owner/repo");
  fireEvent.change(screen.getByLabelText("搜索更新动态"), { target: { value: "other" } });
  fireEvent.click(screen.getByText("加载更早的动态"));
  expect(await screen.findByText("other/repo")).toBeTruthy();
  expect(request).toHaveBeenCalledWith("updates", expect.objectContaining({ cursor: "older" }));
});

it.each(["v1", "v2"])("仅相同仓库和版本展示中文要点，并保留原文 %s", async tag => {
  vi.mocked(request).mockResolvedValueOnce({ events: [event] })
    .mockResolvedValueOnce({ ...event, release: { tag }, notes: "**Original notes**" });
  render(<UpdateFeed active />);
  fireEvent.click(await screen.findByText("owner/repo"));
  expect((await screen.findByText("Original notes")).tagName).toBe("STRONG");
  expect(!!screen.queryByText("优化了启动速度。")).toBe(tag === "v1");
});

it("处理动态时阻止打开详情，允许最新版本推送刷新列表", async () => {
  let finish!: () => void;
  vi.mocked(request)
    .mockResolvedValueOnce({ events: [event] })
    .mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }))
    .mockResolvedValue({ events: [{ ...event, release: { tag: "v2" } }] });
  const { rerender } = render(<UpdateFeed active />);
  fireEvent.click(await screen.findByText("忽略此版本"));
  expect(screen.getByText("owner/repo").closest("button")?.disabled).toBe(true);
  state.snapshot.favorites = [{ repository: "owner/repo" }];
  rerender(<UpdateFeed active />);
  expect(await screen.findByText("v2")).toBeTruthy();
  await act(async () => finish());
  await waitFor(() => expect(screen.getByText("owner/repo").closest("button")?.disabled).toBe(false));
});
