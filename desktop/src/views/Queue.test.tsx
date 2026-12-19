import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { DropOverlay } from "@/components/DropOverlay";
import { navigate, notify, request } from "@/lib/api";
import { downloadDraft } from "@/lib/navigation";
import { MotionConfig } from "motion/react";
import { Queue, QuickDownload } from "./Queue";

const workspace = { installJobs: [] as object[], installedApps: [] as object[], connected: true, snapshot: {
  lastDirectory: "D:/Downloads", tasks: [] as object[], settings: { limitKib: 0 },
} };

vi.mock("@/lib/api", () => ({
  request: vi.fn(),
  notify: vi.fn(),
  navigate: vi.fn(),
  useWorkspaceSelector: (select: (state: unknown) => unknown) =>
    select(workspace),
}));

const repo = "https://github.com/o/r/releases/tag/v1";
const links = ["a.zip", "b.exe"].map(file => `https://github.com/o/r/releases/download/v1/${file}`);
const assets = { kind: "links", source: links.join("\n"), count: 2 };
const release = { kind: "repository", source: repo };

afterEach(() => {
  cleanup();
  vi.resetAllMocks();
  workspace.snapshot.tasks = [];
  workspace.installJobs = [];
  workspace.installedApps = [];
});

it("快速栏从空态切换到版本页、多附件及混合提示", async () => {
  render(<QuickDownload />);
  const field = screen.getByLabelText("快速下载");
  expect(screen.getByText("Ctrl V")).toBeTruthy();
  vi.mocked(request).mockResolvedValueOnce(release);
  fireEvent.change(field, { target: { value: repo } });
  expect(await screen.findByText("仓库 · 选版本")).toBeTruthy();
  expect(screen.getByRole("button", { name: "读取版本" })).toBeTruthy();
  vi.mocked(request).mockResolvedValueOnce(assets);
  fireEvent.change(field, { target: { value: assets.source } });
  expect(await screen.findByText("2 个附件")).toBeTruthy();
  expect(screen.getByRole("button", { name: "立即下载" })).toBeTruthy();
  fireEvent.change(field, { target: { value: [repo, ...links].join("\n") } });
  expect(screen.getByText("请分开输入")).toBeTruthy();
});

function drag(type: string, text: string, format = "text/plain") {
  const event = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperty(event, "dataTransfer", { value: {
    types: [format], getData: (key: string) => key === format ? text : "",
  } });
  fireEvent(window, event);
}

it("穿过子元素不闪烁，忽略 URI 注释，附件直链调用快速入队", async () => {
  render(<DropOverlay />);
  vi.mocked(request).mockResolvedValueOnce(assets).mockResolvedValueOnce({
    items: links.map(input => ({ input, status: "created" })),
  });
  drag("dragenter", "");
  drag("dragenter", "");
  drag("dragleave", "");
  expect(screen.getByText("松手即可解析或加入下载")).toBeTruthy();
  drag("drop", "# comment\r\n" + links.join("\r\n"), "text/uri-list");
  expect(request).toHaveBeenCalledWith("recognize", { text: assets.source });
  await waitFor(() => expect(notify).toHaveBeenCalledWith(expect.stringContaining("已加入"), "success"));
  expect(request).toHaveBeenCalledWith("create", { urls: links, directory: "D:/Downloads", route: null });
});

it("文本拖放识别到 Release 时自动读取，未识别时给出提示", async () => {
  render(<DropOverlay />);
  vi.mocked(request).mockResolvedValueOnce(release).mockResolvedValueOnce(null);
  drag("drop", "推荐 " + repo);
  await waitFor(() => expect(navigate).toHaveBeenCalledWith("new"));
  expect(downloadDraft).toMatchObject({ source: repo, autoload: true });
  drag("drop", "invalid");
  await waitFor(() => expect(notify).toHaveBeenCalledWith(expect.stringContaining("GitHub")));
});

it("跳过内部拖动、文件及对话框内拖动", () => {
  const { rerender } = render(<DropOverlay />);
  drag("dragstart", repo);
  drag("drop", repo);
  drag("drop", repo, "Files");
  rerender(<><DropOverlay /><div role="dialog" /></>);
  drag("drop", repo);
  expect(request).not.toHaveBeenCalled();
});

it("历史记录按任务显示安装阶段，仅允许安装存在的受支持文件", async () => {
  workspace.installJobs = [
    { taskId: "a", stage: "ready_to_launch", mode: "installer", message: "请确认来源" },
    { taskId: "b", stage: "completed", mode: "portable_zip", appId: "chat" },
  ];
  workspace.installedApps = [{ appId: "chat", executableExists: true }];
  const items = ["a.exe", "b.zip", "c.MSIX", "d.txt", "e.msi"].map(filename => ({
    task: { id: filename[0], filename, status: "completed" }, fileState: filename === "e.msi" ? "missing" : "present",
  }));
  vi.mocked(request).mockResolvedValueOnce({ items, page: 1, total: items.length }).mockResolvedValue({ stage: "ready_to_launch" });
  render(<Queue />);
  fireEvent.click(screen.getByRole("tab", { name: /已完成/ }));
  expect(await screen.findByText("请确认来源")).toBeTruthy();
  await act(async () => fireEvent.click(screen.getByText("启动安装向导")));
  expect(request).toHaveBeenCalledWith("launchInstaller", { taskId: "a" });
  await act(async () => fireEvent.click(screen.getByText("打开软件")));
  expect(request).toHaveBeenCalledWith("launchInstalledApp", { appId: "chat" });
  const manual = screen.getAllByText("安装 / 解压");
  expect(manual).toHaveLength(2);
  await act(async () => fireEvent.click(manual[1]));
  expect(request).toHaveBeenCalledWith("installCompletedTask", { taskId: "c" });
});

it("历史任务不触发完成提示，刚完成的任务保留原位置并按时消失", async () => {
  const task = { id: "a", filename: "a.zip", status: "downloading", downloaded: 90, total: 100 };
  const queued = { ...task, id: "b", filename: "b.zip", status: "queued" };
  const history = { ...task, id: "c", filename: "c.zip", status: "completed" };
  workspace.snapshot.tasks = [task, queued, history];
  const { container, rerender } = render(<MotionConfig reducedMotion="never"><Queue /></MotionConfig>);
  expect(container.querySelector(".is-completing")).toBeNull();
  workspace.snapshot.tasks = [{ ...task, status: "completed" }, queued, history];
  rerender(<MotionConfig reducedMotion="user"><Queue /></MotionConfig>);
  expect(container.querySelector(".task-row:first-child.is-completing")?.textContent).toContain("a.zip");
  await waitFor(() => expect(container.querySelector(".is-completing")).toBeNull(), { timeout: 2200 });
  expect(container.querySelectorAll(".task-row")).toHaveLength(1);
});
