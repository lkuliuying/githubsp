import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { connect, navigate, resetWorkspaceForTests, useWorkspace } from "@/lib/api";
import { downloadDraft, openStoreApp } from "@/lib/navigation";
import { ConfirmProvider } from "@/components/common";
import { Store } from "./Store";
import { NewDownload } from "./NewDownload";
import { MySoftware } from "./MySoftware";

const events = new Map<string, (event: { payload: unknown }) => void>();
vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true, invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, handle: (e: { payload: unknown }) => void) => {
    events.set(name, handle);
    return () => events.delete(name);
  },
}));

const app = {
  id: "chat", repository: "demo/chat", name: "小助手", tagline: "离线聊天", summary: "支持本地模型。",
  category: "ai", tags: ["写作"], featured: true, beginnerBadges: ["免费开源"],
  installStrategy: { preferredMode: "installer", assetPatterns: { portableX64: "*.zip" } },
  latestSnapshot: { tag: "v2", summaryZh: "优化内存占用。" },
};
const index = {
  categories: [{ id: "ai", name: "AI 软件专区", highlight: true }, { id: "media", name: "影音图像" }],
  collections: [{ id: "starter", title: "免费开源 AI 神器入门", appIds: ["chat"], description: "推荐给新手" }],
  apps: [app, { ...app, id: "image", repository: "demo/image", category: "media", name: "看图",
    summary: "浏览照片。", tagline: "快速看图", tags: ["相册"] }],
};
const resolution = { mode: "installer", asset: { name: "setup.exe", size: 2048 }, hardwareNote: "建议 8 GB 显存" };
const preview = { resolution, appId: "chat", versionTag: "v2", smartScreenMessage: "请核对签名",
  alternatives: [{ mode: "portable_zip", asset: { name: "portable.zip", size: 1024 } }] };
const hardware = { arch: "x64", gpus: [], memoryGb: 16 };
const snapshot = { revision: 1, tasks: [], settings: { store: { createDesktopShortcut: false, createStartMenuShortcut: true } },
  diagnostics: [], favorites: [], watchState: { repositories: {} }, checking: {}, apiStatus: {} };
const values: Record<string, unknown> = {};
let controller: AbortController;
const calls = (type: string) => vi.mocked(invoke).mock.calls.map(([, args]) =>
  (args as { request: { type: string } }).request).filter(r => r.type === type);

beforeEach(() => {
  controller = new AbortController();
  Object.assign(values, {
    bootstrap: { snapshot, hardware, hasExistingUsage: false },
    storeIndex: { index, hardware, installedApps: [], installJobs: [], source: "bundled", refreshError: "无法联网" },
    installJobs: [], installedApps: [], storePreviewInstall: preview, storeInstall: { watchError: null },
    browse: { repository: "code/raw", releases: [] }, storeAlternatives: [app],
    softwareProjects: [],
  });
  vi.mocked(invoke).mockImplementation(async (_, args) => values[(args as { request: { type: string } }).request.type]);
});
afterEach(() => {
  controller.abort();
  cleanup();
  resetWorkspaceForTests();
  vi.clearAllMocks();
  downloadDraft.source = "";
  downloadDraft.autoload = false;
  downloadDraft.latestOnly = false;
});
async function show() {
  await connect(controller.signal);
  render(<Store />);
  await screen.findByText("小助手");
}
const button = (name: string) => screen.getByRole("button", { name });
const install = () => fireEvent.click(screen.getAllByRole("button", { name: "一键安装" })[0]);

it("内置目录离线可用，AI 高亮、分类、中文摘要与标签搜索，重试强制刷新", async () => {
  await show();
  expect(screen.getByText(/正在使用内置目录/)).toBeTruthy();
  expect(button("AI 软件专区").dataset.highlight).toBe("true");
  fireEvent.click(button("AI 软件专区"));
  expect(screen.queryByText("看图")).toBeNull();
  expect(screen.getByText("小助手")).toBeTruthy();
  fireEvent.click(within(screen.getByRole("group", { name: "软件分类" })).getByText("全部"));
  const search = screen.getByLabelText("搜索商店软件");
  fireEvent.change(search, { target: { value: "照片" } });
  expect(screen.queryByText("小助手")).toBeNull();
  expect(screen.getByText("看图")).toBeTruthy();
  fireEvent.change(search, { target: { value: "写作" } });
  expect(screen.getByText("小助手")).toBeTruthy();
  await act(async () => fireEvent.click(button("重试")));
  expect(calls("storeIndex").at(-1)).toMatchObject({ forceRefresh: true });
});

it("合集按清单展示，批量关注不会触发安装", async () => {
  await show();
  fireEvent.click(screen.getByText("免费开源 AI 神器入门"));
  expect(within(screen.getByRole("dialog")).getByText("离线聊天")).toBeTruthy();
  await act(async () => fireEvent.click(button("批量关注更新")));
  expect(calls("favoriteAdd")).toEqual([{ type: "favoriteAdd", input: "https://github.com/demo/chat" }]);
  expect(calls("storeInstall")).toHaveLength(0);
});

it("确认前只预览，切换便携版并沿用快捷方式设置，关注失败保留任务", async () => {
  values.storeInstall = { watchError: "权限不足" };
  await show();
  render(<Probe />);
  install();
  expect(await screen.findByText("setup.exe")).toBeTruthy();
  expect(screen.getByText("建议 8 GB 显存")).toBeTruthy();
  expect(screen.getByText("请核对签名")).toBeTruthy();
  expect(calls("storeInstall")).toHaveLength(0);
  fireEvent.click(button("便携免安装 · 自动解压"));
  expect(screen.getByText("portable.zip")).toBeTruthy();
  await act(async () => fireEvent.click(button("开始安装")));
  expect(calls("storeInstall")).toEqual([expect.objectContaining({ repository: app.repository, appId: "chat",
    mode: "portable_zip", watchRepo: true, autoLaunchInstaller: false, createDesktopShortcut: false, createStartMenuShortcut: true })]);
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.getByText("已加入下载队列，关注失败：权限不足")).toBeTruthy();
});

it("仅下载先读取最新版，展开历史从第一页开始，预发布和手动重读走列表", async () => {
  await show();
  fireEvent.click(screen.getAllByRole("button", { name: "仅下载" })[0]);
  const input = "https://github.com/demo/chat";
  expect(downloadDraft).toMatchObject({ source: input, autoload: true, latestOnly: true });
  const latest = { id: 2, tag: "v2", assets: [] };
  values.browse = { repository: app.repository, releases: [latest], page: 0, hasMore: true };
  values.selectAssets = { candidates: [], selectedUrls: [] };
  render(<NewDownload />);
  const history = await screen.findByRole("button", { name: "加载全部历史版本" });
  expect(calls("browse")).toEqual([{ type: "browse", input, page: 0, includePrerelease: false }]);
  values.browse = { repository: app.repository, releases: [latest], page: 1, hasMore: true };
  await act(async () => fireEvent.click(history));
  expect(calls("browse").at(-1)).toMatchObject({ input, page: 1, includePrerelease: false });
  await act(async () => fireEvent.click(button("更多版本")));
  expect(calls("browse").at(-1)).toMatchObject({ page: 2 });
  await act(async () => fireEvent.click(button("读取版本")));
  expect(calls("browse").at(-1)).toMatchObject({ page: 1, includePrerelease: false });
  await act(async () => fireEvent.click(screen.getByLabelText("显示预发布版本")));
  expect(calls("browse").at(-1)).toMatchObject({ page: 1, includePrerelease: true });
  await act(async () => fireEvent.click(screen.getAllByRole("button", { name: "仅下载" })[0]));
  expect(calls("browse")).toHaveLength(6);
  expect(calls("browse").at(-1)).toMatchObject({ page: 1, includePrerelease: true });
});

it("详情中的仅下载与全部版本和附件分别选择最新版和完整列表", async () => {
  await show();
  for (const [label, latestOnly] of [["仅下载", true], ["全部版本与附件", false]] as const) {
    act(() => openStoreApp(app.repository));
    const dialog = await screen.findByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: label }));
    expect(downloadDraft).toMatchObject({ source: "https://github.com/demo/chat", autoload: true, latestOnly });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  }
});

it("更多操作的全部版本回到原始下载页", async () => {
  await show();
  fireEvent.click(button("小助手 的更多操作"));
  fireEvent.click(await screen.findByText("全部版本"));
  expect(downloadDraft).toMatchObject({ source: "https://github.com/demo/chat", autoload: true, latestOnly: false });
  render(<NewDownload />);
  await waitFor(() => expect(calls("browse")[0]).toMatchObject({ page: 1, includePrerelease: false }));
  expect(calls("storeInstall")).toHaveLength(0);
});

it("缓存页可定位仓库，预览手动回退关闭所有弹窗", async () => {
  await show();
  act(() => openStoreApp("DEMO/chat"));
  expect(await screen.findByText("优化内存占用。")).toBeTruthy();
  fireEvent.click(within(screen.getByRole("dialog")).getByText("一键安装"));
  await screen.findByText("setup.exe");
  fireEvent.click(button("改为仅下载 / 手动选附件"));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(downloadDraft.source).toBe("https://github.com/demo/chat");
});

function Probe() {
  const { view, installJobs, message } = useWorkspace();
  return <><p>{view}/{installJobs.length}</p><p>{message?.text}</p></>;
}

it.each([[false, "", "store"], [true, "", "queue"], [false, "queue", "queue"], [true, "store", "store"]])(
  "使用记录 %s、启动设置 %s 进入 %s", async (hasExistingUsage, defaultStartView, expected) => {
    values.bootstrap = { hasExistingUsage, snapshot: { ...snapshot, settings: { store: { defaultStartView } } } };
    await connect(controller.signal);
    render(<Probe />);
    expect(screen.getByText(expected + "/0")).toBeTruthy();
  });

it("启动中手动选页优先，恢复焦点同步作业，卸载释放监听", async () => {
  const ready = connect(controller.signal);
  navigate("settings");
  await ready;
  render(<Probe />);
  act(() => events.get("store-install-state")!({ payload: [{ taskId: "a", stage: "completed" }] }));
  expect(await screen.findByText("settings/1")).toBeTruthy();
  expect(calls("installedApps")).toHaveLength(1);
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(await screen.findByText("settings/0")).toBeTruthy();
  await act(async () => events.get("window-activated")!({ payload: null }));
  expect(calls("installJobs")).toHaveLength(3);
  controller.abort();
  expect(events.size).toBe(0);
  window.dispatchEvent(new Event("focus"));
  expect(calls("installJobs")).toHaveLength(3);
});

it("粘贴收录项目显示精选，源码项目推荐可安装替代软件", async () => {
  await connect(controller.signal);
  render(<NewDownload />);
  const input = document.getElementById("source-url")!;
  fireEvent.change(input, { target: { value: "https://github.com/Demo/Chat" } });
  expect(await screen.findByText(/商店精选 · 小助手/)).toBeTruthy();
  fireEvent.change(input, { target: { value: "https://github.com/code/raw" } });
  fireEvent.click(button("读取版本"));
  expect(await screen.findByText("小助手")).toBeTruthy();
  expect(calls("storeAlternatives")[0]).toMatchObject({ query: "code/raw" });
});

it("同一仓库的向导记录不会覆盖托管版，卸载必须再次确认并显示警告", async () => {
  const record = { appId: app.id, repository: app.repository, versionTag: "v1", displayName: "小助手", executableExists: true, mode: "managed_portable" };
  values.installedApps = [record, { ...record, appId: "installer-chat", mode: "installer_launched" }];
  values.uninstallInstalledApp = { warnings: ["快捷方式清理失败"] };
  await connect(controller.signal);
  render(<ConfirmProvider><MySoftware /><Probe /></ConfirmProvider>);
  expect(await screen.findByText("已启动安装向导")).toBeTruthy();
  await act(async () => fireEvent.click(button("打开")));
  expect(calls("launchInstalledApp")[0]).toMatchObject({ appId: app.id });
  fireEvent.click(button("demo/chat 的更多操作"));
  fireEvent.click(await screen.findByText("卸载软件"));
  expect(calls("uninstallInstalledApp")).toHaveLength(0);
  const dialog = await screen.findByRole("dialog");
  values.installedApps = [];
  fireEvent.click(within(dialog).getByRole("button", { name: "卸载软件" }));
  expect(await screen.findByText("已卸载，快捷方式清理失败")).toBeTruthy();
  expect(calls("uninstallInstalledApp")[0]).toMatchObject({ appId: app.id });
});

it("校验文件和异平台附件仍推荐替代软件，保留版本选择和原附件", async () => {
  values.browse = { repository: "code/raw", releases: [{ id: 1, tag: "v1", assets:
    ["linux.zip", "windows.exe.sha256", "source.zip"].map((name, id) => ({ id, name, url: name, hints: [], size: 12 })) }] };
  values.selectAssets = { candidates: [], selectedUrls: [] };
  values.storeAlternatives = [app, ...[1, 2, 3].map(id => ({ ...app, id: String(id), name: "推荐" + id }))];
  await connect(controller.signal);
  render(<NewDownload />);
  fireEvent.change(document.getElementById("source-url")!, { target: { value: "code/raw" } });
  fireEvent.click(button("读取版本"));
  expect(await screen.findByText("推荐2")).toBeTruthy();
  expect(screen.queryByText("推荐3")).toBeNull();
  expect(screen.getByText("linux.zip")).toBeTruthy();
  expect(document.getElementById("release-version")).toBeTruthy();
});

it("我的软件以托管版本判断更新，升级沿用便携方式", async () => {
  const record = { appId: app.id, repository: app.repository, versionTag: "v1", executableExists: true, mode: "managed_portable" };
  values.installedApps = [record];
  values.bootstrap = { snapshot: { ...snapshot, favorites: [{ repository: app.repository, latest: { tag: "v2" } }] } };
  values.storePreviewInstall = { ...preview, resolution: preview.alternatives[0], alternatives: [] };
  await connect(controller.signal);
  render(<MySoftware />);
  fireEvent.click(await screen.findByText("更新到 v2"));
  await screen.findByText("portable.zip");
  await act(async () => fireEvent.click(button("开始安装")));
  expect(calls("storeInstall")[0]).toMatchObject({ mode: "portable_zip", appId: app.id });
});
