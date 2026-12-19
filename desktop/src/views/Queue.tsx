import { inProgress, installable, jobLabels, LaunchInstaller, LocalInstall } from "@/components/Install";
import { openRepository, openStoreApp } from "@/lib/navigation";
import { Select } from "@/components/ui/select";
import { PageHeader, usePageActive } from "@/components/PageActivity";
import { AnimatePresence, motion, useIsPresent } from "motion/react";
import { EASE_TIGHT, useMotionDisabled, useOverlayMotion, POPOVER_VARIANTS } from "@/lib/motion";
import { useFlipList } from "@/lib/useFlipList";
import { memo, useLayoutEffect, useEffect, useMemo, useRef, useState, type Ref } from "react";
import {
  ArrowDownToLine,
  GitBranch,
  MousePointer2,
  Package,
  ArrowDown,
  ArrowUp,
  Copy,
  File,
  FileX,
  Link as LinkIcon,
  ChevronRight,
  FolderOpen,
  GripVertical,
  Pause,
  Play,
  RotateCcw,
  Search,
  Trash2,
  TriangleAlert,
  X,
  Zap,
} from "lucide-react";
import { navigate, notify, request, useWorkspaceSelector } from "@/lib/api";
import {
  bytes,
  date,
  duration,
  fileStateLabels,
  relativeTime,
  activeTask,
  running,
  statusLabels,
  terminal,
  type HistoryPage,
  type Task,
  type InstallJob,
  routeOptions,
} from "@/lib/model";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Menu } from "@/components/Menu";
import { Pager, clampPage, usePageSize } from "@/components/Pager";
import { mixedAddresses, pasteSource, recognizeSource } from "@/lib/pasteSource";
import type { LinkSuggestion } from "@/lib/clipboard";
import { quickDownload } from "@/lib/actions";
import { Empty, ErrorBox, useConfirm, useJob } from "@/components/common";
import { TaskProgress } from "@/components/TaskProgress";
import { CopyButton } from "@/components/CopyButton";
import { useSpringThumb } from "@/lib/useSpringThumb";
import { useDragSort } from "@/lib/useDragSort";
import { SpeedLimitPopover } from "@/components/SpeedLimitPopover";
import { RollingNumber } from "@/components/RollingNumber";
import { useWideLayout } from "@/components/PageRail";
import { QueueOverview } from "./RailPanels";

type Filter = "unfinished" | "active" | "paused" | "failed" | "done";
const resumable = (task: Task) =>
  ["paused", "failed", "waiting_network"].includes(task.status);
const matches: Record<Exclude<Filter, "done">, (task: Task) => boolean> = {
  unfinished: (task) => !terminal(task.status),
  active: (task) =>
    activeTask(task) || task.status === "queued",
  paused: (task) => ["paused", "waiting_network"].includes(task.status),
  failed: (task) => task.status === "failed",
};
const verificationLabels: Record<string, string> = {
  verified: "SHA-256 校验通过",
  unverified: "没有官方摘要",
  pending: "等待校验",
  failed: "校验失败",
};
/** 失败原因优先显示分类后的说明，其次是原始错误。 */
const failureText = (task: Task) => task.failure?.message || task.error || "";

function CompletionCheck() {
  const reduced = useMotionDisabled();
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <motion.path d="M4 12l5 5L20 6" initial={reduced ? false : { pathLength: 0 }}
        animate={{ pathLength: 1 }} transition={{ duration: 0.24, ease: EASE_TIGHT }} />
    </svg>
  );
}

function InstallStage({ job }: { job?: InstallJob }) {
  if (!job) return null;
  const label = job.mode === "installer" && job.stage === "completed" ? "已启动安装向导"
    : job.stage === "installing" && job.mode !== "portable_zip" ? "正在安装" : jobLabels[job.stage];
  return <div className="install-stage" data-stage={job.stage}>
    <strong>{label}</strong><span title={job.message}>{job.message}</span>
  </div>;
}

export const Queue = memo(function Queue() {
  const visible = usePageActive();
  const { snapshot, connected } = useWorkspaceSelector(
    ({ snapshot, connected }) => ({ snapshot, connected }),
    (prev, next) => prev.connected === next.connected && (!visible || prev.snapshot === next.snapshot),
  );
  const jobs = useWorkspaceSelector(s => s.installJobs);
  const installed = useWorkspaceSelector(s => s.installedApps);
  const jobFor = (task: Task) => jobs?.find(j => j.taskId === task.id);
  const [filter, setFilter] = useState<Filter>("unfinished");
  const [query, setQuery] = useState("");
  const [selection, select] = useState<string | null>(null);
  const detailTrigger = useRef<HTMLButtonElement | null>(null);
  const detailClose = useRef<HTMLButtonElement | null>(null);
  const restoreTriggerFocus = useRef(false);
  const { busy, run } = useJob();
  const confirm = useConfirm();
  const pageRef = useRef<HTMLElement>(null);
  const wide = useWideLayout(pageRef);

  // ---- 已完成：分页读取历史 ----
  const [doneStatus, setDoneStatus] = useState<"completed" | "cancelled">(
    "completed",
  );
  const filterThumb = useSpringThumb(filter);
  const doneThumb = useSpringThumb(doneStatus);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = usePageSize("queue");
  const [history, setHistory] = useState<HistoryPage | null>(null);
  const [historyError, setHistoryError] = useState("");
  const [loading, setLoading] = useState(false);
  const [revision, refresh] = useState(0);
  useEffect(() => {
    if (filter !== "done" || !connected || !visible) return;
    let cancelled = false;
    setLoading(true);
    const timer = setTimeout(() => {
      request<HistoryPage>("history", { query, status: doneStatus, page, pageSize })
        .then((value) => {
          if (!cancelled) {
            setHistory(value);
            if (page > value.page) setPage(value.page);
            setHistoryError("");
          }
        })
        .catch((reason) => {
          if (!cancelled) setHistoryError(String(reason));
        })
        .finally(() => {
          if (!cancelled) setLoading(false);
        });
    }, 180);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [filter, doneStatus, query, page, pageSize, revision, snapshot?.historyRevision, connected, visible]);

  // 拖动排序后先按新顺序显示，等后端推送新的队列版本再以快照为准；失败时撤回。
  const [order, setOrder] = useState<string[] | null>(null);
  useEffect(() => setOrder(null), [snapshot?.queueRevision]);
  // 后端的 queuePosition 是排序序号而非名次，这里换算成等待中的第几位。
  const waiting = useMemo(() => {
    const queued = (snapshot?.tasks ?? [])
      .filter((task) => task.status === "queued")
      .sort(
        (a, b) =>
          (a.queuePosition ?? 0) - (b.queuePosition ?? 0) ||
          a.createdAt - b.createdAt ||
          a.id.localeCompare(b.id),
      );
    if (!order) return queued;
    const rank = new Map(order.map((id, index) => [id, index]));
    return [...queued].sort(
      (a, b) => (rank.get(a.id) ?? Infinity) - (rank.get(b.id) ?? Infinity),
    );
  }, [snapshot?.tasks, order]);
  const waitingRank = useMemo(
    () => new Map(waiting.map((task, index) => [task.id, index])),
    [waiting],
  );
  // 列表分三段：正在处理的在最上面，排队的按名次接在后面，暂停、失败等其余任务最后；
  // 第一段和第三段按添加时间从新到旧。
  const tasks = useMemo(() => {
    const group = (task: Task) =>
      task.status === "queued"
        ? 1
        : running(task.status) && task.status !== "waiting_network"
          ? 0
          : 2;
    return [...(snapshot?.tasks ?? [])].sort(
      (a, b) =>
        group(a) - group(b) ||
        (waitingRank.get(a.id) ?? 0) - (waitingRank.get(b.id) ?? 0) ||
        b.createdAt - a.createdAt ||
        b.id.localeCompare(a.id),
    );
  }, [snapshot?.tasks, waitingRank]);
  const unfinished = useMemo(() => tasks.filter(matches.unfinished), [tasks]);
  const queueRank = (task: Task) => {
    const rank = waitingRank.get(task.id);
    return rank === undefined ? "—" : rank + 1;
  };
  const counts = useMemo(
    () => ({
      unfinished: unfinished.length,
      active: tasks.filter(matches.active).length,
      paused: tasks.filter(matches.paused).length,
      failed: tasks.filter(matches.failed).length,
      done: snapshot?.completedTasks ?? 0,
    }),
    [unfinished.length, tasks, snapshot?.completedTasks],
  );
  const reduced = useMotionDisabled();
  const timers = useRef(new Set<ReturnType<typeof setTimeout>>());
  useEffect(() => () => {
    timers.current.forEach(clearTimeout);
    timers.current.clear();
  }, []);
  // 在原位置短暂保留刚完成的任务，历史记录不会进入上一帧的未完成列表。
  const [recent, setRecent] = useState<string[]>([]);
  const filtered = useMemo(
    () => filter === "done" ? [] : tasks.filter(task =>
      matches[filter](task) &&
      `${task.filename} ${task.repository ?? ""} ${task.tag ?? ""}`
        .toLowerCase().includes(query.toLowerCase()),
    ),
    [tasks, filter, query],
  );
  const visibleTasks = useMemo(() => {
    if (!recent.length || reduced || !visible || filter === "done") return filtered;
    const completed = new Map(tasks.filter(t => t.status === "completed").map(t => [t.id, t]));
    const rows = [...filtered];
    recent.forEach((id, index) => {
      const task = completed.get(id);
      if (task) rows.splice(index, 0, task);
    });
    return rows;
  }, [tasks, filtered, recent, visible, reduced, filter]);
  const rowIds = visibleTasks.map(task => task.id).join("\0");
  useLayoutEffect(() => {
    setRecent(visible && !reduced && rowIds ? rowIds.split("\0") : []);
  }, [visible, reduced, rowIds, filter, query]);
  const finishing = useRef(new Set<string>());
  useLayoutEffect(() => {
    const changed = visibleTasks.filter(t => t.status === "completed" && !finishing.current.has(t.id));
    if (!changed.length) return;
    const ids = new Set(changed.map(t => t.id));
    ids.forEach(id => finishing.current.add(id));
    const timer = setTimeout(() => {
      timers.current.delete(timer);
      ids.forEach(id => finishing.current.delete(id));
      setRecent(old => old.filter(id => !ids.has(id)));
    }, 1400);
    timers.current.add(timer);
  }, [visibleTasks]);
  const doneTasks = filter === "done" ? (history?.items ?? []) : [];
  // 记住已经出现过的任务；之后新加入的任务短暂高亮。首次加载时不高亮。
  const known = useRef<Set<string> | null>(null);
  const [fresh, setFresh] = useState<Set<string>>(() => new Set());
  useEffect(() => {
    if (!snapshot) return;
    const ids = snapshot.tasks.map((task) => task.id);
    if (!known.current) {
      known.current = new Set(ids);
      return;
    }
    const added = ids.filter((id) => !known.current!.has(id));
    added.forEach((id) => known.current!.add(id));
    if (!added.length) return;
    setFresh((old) => new Set([...old, ...added]));
    const timer = setTimeout(() => {
      timers.current.delete(timer);
      setFresh((old) => {
        const next = new Set(old);
        added.forEach((id) => next.delete(id));
        return next;
      });
    }, 1700);
    timers.current.add(timer);
  }, [snapshot?.tasks]);
  // 未完成列表在前端分页；已完成列表由后端按页返回。
  const listPage = clampPage(page, visibleTasks.length, pageSize);
  useEffect(() => {
    if (filter !== "done" && page > listPage) setPage(listPage);
  }, [filter, page, listPage]);
  const pagedTasks = visibleTasks.slice((listPage - 1) * pageSize, listPage * pageSize);
  // 只有在不搜索时、本页至少两个排队任务才能拖动；排队任务在列表里是连续的一段。
  const sortable = query
    ? []
    : pagedTasks.filter((task) => task.status === "queued").map((task) => task.id);
  const moveTo = (id: string, target: number) => {
    const ids = waiting.map((task) => task.id);
    const from = ids.indexOf(id);
    if (from === -1 || target < 0 || target >= ids.length) return;
    ids.splice(from, 1);
    ids.splice(target, 0, id);
    setOrder(ids);
    void run(async () => {
      try {
        await request("reorder", { id, direction: "to", index: target });
      } catch (error) {
        setOrder(null);
        throw error;
      }
    });
  };
  const drag = useDragSort({
    ids: sortable,
    disabled: !connected || busy || sortable.length < 2,
    onMove: (id, to) => {
      const targetId = sortable[to];
      if (!targetId) return;
      const targetIndex = waitingRank.get(targetId);
      if (targetIndex !== undefined) moveTo(id, targetIndex);
    },
    onStep: (id, direction) =>
      run(() => request("reorder", { id, direction })),
  });
  const listRef = useFlipList(
    filter === "done" ? doneTasks.map(item => item.task.id) : pagedTasks.map(task => task.id),
    filter,
    !!drag.dragging || !visible,
  );
  const selected =
    visibleTasks.find((task) => task.id === selection) ??
    doneTasks.find((item) => item.task.id === selection)?.task;
  useEffect(() => {
    if (selection && !selected) select(null);
  }, [selected, selection]);
  useEffect(() => {
    if (selected) detailClose.current?.focus({ preventScroll: true });
    else if (restoreTriggerFocus.current) {
      // 窄窗口先恢复列表可见性，再把焦点还给任务按钮。
      detailTrigger.current?.focus({ preventScroll: true });
      restoreTriggerFocus.current = false;
    }
  }, [selected?.id]);
  const closeDetails = () => {
    restoreTriggerFocus.current = true;
    select(null);
  };
  const changeFilter = (next: Filter) => {
    if (next !== filter) setRecent([]);
    setFilter(next);
    setPage(1);
    select(null);
  };
  const act = (task: Task, action: string) =>
    run(async () => {
      if (
        ["cancel", "remove"].includes(action) &&
        !(await confirm(
          action === "cancel" ? "取消这个下载？" : "移除这条记录？",
          action === "cancel"
            ? "下载将停止，已下载的部分会被清理。"
            : "只移除记录，已经下载的文件会保留。",
          action === "cancel" ? "取消下载" : "移除记录",
        ))
      )
        return;
      await request("action", { id: task.id, action });
      if (action === "remove") refresh((value) => value + 1);
    });
  const redownload = (task: Task) =>
    run(async () => {
      const result = await request<{
        items: { status: string; message: string | null }[];
      }>("create", { urls: [task.url], directory: task.directory, route: null });
      const failure = result.items.find((item) => item.status !== "created");
      if (failure)
        throw new Error(failure.message || "没能加入队列，请检查链接和保存位置");
      notify("已重新加入下载队列", "success");
    });
  const openFolder = (task: Task) =>
    run(() => request("openDirectory", { taskId: task.id }));
  const nameButton = (task: Task) => (
    <button
      className="task-name-button"
      title={task.filename}
      aria-label={`查看 ${task.filename} 的任务详情`}
      aria-expanded={selected?.id === task.id}
      aria-controls={selected?.id === task.id ? "task-inspector" : undefined}
      onClick={(event) => {
        detailTrigger.current = event.currentTarget;
        select(task.id);
      }}
    >
      {task.filename}
    </button>
  );
  const openRow = (event: React.MouseEvent<HTMLElement>) => {
    event.currentTarget
      .closest(".task-row-main")
      ?.querySelector<HTMLButtonElement>(".task-name-button")
      ?.click();
  };
  const origin = (task: Task, when?: number) => (
    <span className="task-origin">
      <span>{task.repository || "GitHub Release"}{task.tag && ` · ${task.tag}`}</span>
      {when && (
        <>
          {" · "}
          <time title={new Date(when).toLocaleString("zh-CN")} onClick={openRow}>
            {relativeTime(when)}
          </time>
        </>
      )}
    </span>
  );

  const inspector = (task: Task) => (
    <TaskInspector
      task={task}
      busy={busy || !connected}
      closeRef={detailClose}
      onClose={closeDetails}
      onAct={act}
      onRedownload={redownload}
      run={run}
    />
  );
  const tabs: [Filter, string][] = [
    ["unfinished", "未完成"],
    ["active", "进行中"],
    ["paused", "已暂停"],
    ["failed", "失败"],
    ["done", "已完成"],
  ];
  const welcome = filter === "unfinished" && !query && !tasks.length && !snapshot?.totalTasks;
  return (
    <section
      ref={pageRef}
      className={`page queue-page ${wide ? "has-rail" : ""}`}
      tabIndex={-1}
    >
      <PageHeader>
        <div>
          <h1>
            下载队列
            {counts.unfinished > 0 && (
              <span className="count-label" title="未完成的任务">
                <RollingNumber value={counts.unfinished} />
              </span>
            )}
          </h1>
        </div>
        <div className="header-actions">
          <div className="header-stats" aria-label="下载概况">
            <span>
              <i className="live-dot" data-active={tasks.some(activeTask) || undefined} />
              <strong>
                <RollingNumber value={tasks.filter(activeTask).length} />
              </strong>
              正在处理
            </span>
            <span>
              <strong>
                <RollingNumber value={tasks.filter((t) => t.status === "queued").length} />
              </strong>
              等待中
            </span>
            <span className="header-speed">
              {bytes(tasks.reduce((sum, t) => sum + t.speed, 0))}/s
            </span>
            {snapshot && (
              <SpeedLimitPopover settings={snapshot.settings} disabled={!connected} />
            )}
          </div>
          <Button variant="default" aria-label="新建下载" tooltip="新建下载 (Ctrl+N)" onClick={() => navigate("new")}>
            <ArrowDownToLine size={16} />
            <span className="collapsible-label">新建下载</span>
          </Button>
        </div>
      </PageHeader>
      <div className="page-split">
      <div className="page-main">
      <div className="queue-top">
        <QuickDownload />
      </div>
      <div className={`workbench ${selected && !wide ? "has-inspector" : ""}`}>
        <div className="task-list-pane" data-welcome={welcome || undefined}>
          <div className="list-toolbar">
            <div
              className="tabs"
              role="tablist"
              aria-label="筛选下载任务"
              ref={filterThumb.root}
            >
              <span className="tab-thumb" ref={filterThumb.thumb} aria-hidden="true" />
              {tabs.map(([key, label]) => (
                <button
                  role="tab"
                  aria-selected={filter === key}
                  className={filter === key ? "selected" : ""}
                  key={key}
                  onClick={() => changeFilter(key)}
                >
                  {label}
                  {counts[key] > 0 && (
                    <span
                      className={`tab-count ${key === "failed" ? "is-danger" : ""}`}
                    >
                      <RollingNumber value={counts[key]} />
                    </span>
                  )}
                </button>
              ))}
            </div>
            <div className="list-tools">
            {filter === "done" ? (
              <>
                <div
                  className="segmented"
                  role="group"
                  aria-label="已完成类型"
                  ref={doneThumb.root}
                >
                  <span className="tab-thumb" ref={doneThumb.thumb} aria-hidden="true" />
                  {(
                    [
                      ["completed", "下载完成"],
                      ["cancelled", "已取消"],
                    ] as const
                  ).map(([key, label]) => (
                    <button
                      key={key}
                      aria-pressed={doneStatus === key}
                      className={doneStatus === key ? "selected" : ""}
                      onClick={() => {
                        setDoneStatus(key);
                        setPage(1);
                      }}
                    >
                      {label}
                    </button>
                  ))}
                </div>
                {doneStatus === "completed" && <Button
                  size="sm"
                  variant="ghost"
                  disabled={!connected || busy || !snapshot?.completedTasks}
                  onClick={() =>
                    run(async () => {
                      if (
                        await confirm(
                          "清空已完成记录？",
                          "所有下载完成的记录都会移除，下载好的文件会保留。",
                          "清空记录",
                        )
                      ) {
                        await request("batchAction", { action: "clear" });
                        refresh((value) => value + 1);
                      }
                    })
                  }
                >
                  <Trash2 size={13} />
                  清空记录
                </Button>}
              </>
            ) : (
              <>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={
                    !connected ||
                    busy ||
                    !tasks.some((t) => ["paused", "failed"].includes(t.status))
                  }
                  onClick={() =>
                    run(() => request("batchAction", { action: "resume" }))
                  }
                >
                  <Play size={13} />
                  全部继续
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={
                    !connected ||
                    busy ||
                    !tasks.some((t) => running(t.status) || t.status === "queued")
                  }
                  onClick={() =>
                    run(() => request("batchAction", { action: "pause" }))
                  }
                >
                  <Pause size={13} />
                  全部暂停
                </Button>
              </>
            )}
            </div>
            <label className="search-box">
              <Search size={15} />
              <Input
                aria-label="搜索任务"
                placeholder="搜索任务"
                value={query}
                onChange={(e) => {
                  setRecent([]);
                  setQuery(e.target.value);
                  setPage(1);
                }}
              />
            </label>
          </div>
          {filter === "done" && historyError && <ErrorBox text={historyError} />}
          <div className="task-list" ref={listRef}>
            {filter === "done" ? (
              doneTasks.length ? (
                doneTasks.map(({ task, fileState }) => {
                  const completed = task.status === "completed";
                  const job = jobFor(task);
                  const managed = job?.stage === "completed" && job.mode !== "installer" &&
                    installed.find(app => app.appId === job.appId && app.executableExists && app.mode !== "installer_launched");
                  const missing = completed && fileState !== "present";
                  return (
                    <article
                      className={`task-row is-done ${selected?.id === task.id ? "is-selected" : ""}`}
                      key={task.id}
                      data-task-id={task.id}
                    >
                      <div
                        className={`file-icon file-${task.status} ${missing ? "is-missing" : ""}`}
                      >
                        {missing ? (
                          <FileX size={19} />
                        ) : completed ? (
                          <File size={19} />
                        ) : (
                          <ArrowDownToLine size={19} />
                        )}
                      </div>
                      <div className="task-row-main">
                        <div className="task-row-heading">
                          {nameButton(task)}
                          {origin(task, task.completedAt || task.createdAt)}
                        </div>
                        <div className="task-row-note">
                          {bytes(task.total ?? task.downloaded)}
                          {missing && (
                            <span className="note-warning">
                              <TriangleAlert size={12} />
                              {fileStateLabels[fileState] ?? "位置未确认"}
                            </span>
                          )}
                        </div>
                        <InstallStage job={job} />
                      </div>
                      <div className="task-row-actions">
                        {job?.stage === "ready_to_launch" && <LaunchInstaller taskId={task.id} />}
                        {managed && <Button size="sm" variant="default" disabled={busy}
                          onClick={() => run(() => request("launchInstalledApp", { appId: managed.appId }))}>打开软件</Button>}
                        {completed && !missing && installable(task.filename) && !(job && inProgress(job)) &&
                          <LocalInstall taskId={task.id} label="安装 / 解压" />}
                        {completed && !missing ? (
                          <Button
                            size="sm"
                            disabled={busy}
                            onClick={() => openFolder(task)}
                          >
                            <FolderOpen size={14} />
                            打开文件夹
                          </Button>
                        ) : (
                          <Button
                            size="sm"
                            disabled={busy || !connected}
                            onClick={() => redownload(task)}
                          >
                            <RotateCcw size={14} />
                            重新下载
                          </Button>
                        )}
                        <Menu
                          label={`${task.filename} 的更多操作`}
                          disabled={busy}
                          items={[
                            !!job && { label: "在商店查看", onSelect: () => openStoreApp(job.repository) },
                            !!task.repository && { label: "仅下载 / 全部版本与附件", onSelect: () => openRepository(task.repository!) },
                            task.status === "completed" &&
                              fileState === "present" && {
                                label: "重新下载",
                                icon: <RotateCcw size={14} />,
                                onSelect: () => redownload(task),
                              },
                            {
                              label: "复制下载链接",
                              icon: <Copy size={14} />,
                              onSelect: () =>
                                run(() => request("copy", { text: task.url })),
                            },
                            {
                              label: "移除记录",
                              icon: <Trash2 size={14} />,
                              danger: true,
                              onSelect: () => act(task, "remove"),
                            },
                          ]}
                        />
                      </div>
                    </article>
                  );
                })
              ) : (
                !loading && (
                  <Empty
                    title={query ? "没有匹配的记录" : "还没有记录"}
                    description={
                      query
                        ? "换个关键词试试。"
                        : doneStatus === "completed"
                          ? "下载完成的文件会出现在这里，可以打开文件夹或重新下载。"
                          : "取消的下载会出现在这里。"
                    }
                  />
                )
              )
            ) : welcome ? (
              <div className="queue-welcome">
                <span className="welcome-icon"><ArrowDownToLine size={26} /></span>
                <h2>开始第一次下载</h2>
                <p>粘贴 GitHub 仓库地址挑选版本，或用附件直链直接下载。</p>
                <Button variant="default" tooltip="新建下载 (Ctrl+N)" onClick={() => navigate("new")}>新建下载</Button>
                <div className="welcome-tips">
                  <button onClick={() => pageRef.current?.querySelector("textarea")?.focus()}>
                    <kbd className="kbd">Ctrl V</kbd> 粘贴链接
                  </button>
                  <button onClick={() => notify("从浏览器拖入仓库或 Release 页面即可选版本，拖入附件直链可直接下载。")}>
                    <MousePointer2 size={15} /> 拖入浏览器链接
                  </button>
                  <button onClick={() => navigate("software")}>
                    <Package size={15} /> 我的软件 · 追踪更新
                  </button>
                </div>
              </div>
            ) : visibleTasks.length === 0 ? (
              <Empty
                title={
                  query || filter !== "unfinished"
                    ? "没有匹配的任务"
                    : "没有正在进行的下载"
                }
                description={
                  query || filter !== "unfinished"
                    ? "换个关键词或筛选条件试试。"
                    : "粘贴 GitHub 仓库、Release 页面或附件链接就能开始下载。"
                }
                action={
                  !query &&
                  filter === "unfinished" && (
                    <Button tooltip="新建下载 (Ctrl+N)" onClick={() => navigate("new")}>新建下载</Button>
                  )
                }
              />
            ) : (
              pagedTasks.map((task) => (
                <article
                  className={`task-row ${selected?.id === task.id ? "is-selected" : ""} ${task.status === "completed" ? "is-completing" : fresh.has(task.id) ? "is-new" : ""} ${drag.dragging === task.id ? "is-dragging" : ""}`}
                  key={task.id}
                  data-task-id={task.id}
                  ref={sortable.length > 1 && sortable.includes(task.id) ? drag.register(task.id) : undefined}
                  data-sortable={(sortable.length > 1 && sortable.includes(task.id)) || undefined}
                >
                  {sortable.length > 1 && sortable.includes(task.id) ? (
                    <button
                      type="button"
                      className={`file-icon file-${task.status} drag-handle`}
                      aria-label={`调整 ${task.filename} 的排队顺序：拖动，或按上下方向键`}
                      title="拖动调整下载顺序"
                      disabled={!connected || busy}
                      {...drag.handle(task.id)}
                    >
                      <ArrowDownToLine size={19} />
                      <GripVertical size={17} />
                    </button>
                  ) : (
                    <div className={`file-icon file-${task.status}`}>
                      {task.status === "completed" ? <CompletionCheck /> : <ArrowDownToLine size={19} />}
                    </div>
                  )}
                  <div className="task-row-main">
                    <div className="task-row-heading">
                      {nameButton(task)}
                      {origin(task)}
                    </div>
                    <TaskProgress task={task} />
                    <InstallStage job={jobFor(task)} />
                    {task.status === "failed" && failureText(task) && (
                      <div className="task-row-note is-danger" onClick={openRow} title={failureText(task)}>
                        {failureText(task)}
                      </div>
                    )}
                  </div>
                  <div className="task-row-tail">
                    <span className={`status status-${task.status}`}>
                      {statusLabels[task.status]}
                    </span>
                    <span className="numeric">
                      {task.speed > 0
                        ? `${bytes(task.speed)}/s`
                        : task.status === "queued"
                          ? `排第 ${queueRank(task)} 位`
                          : "—"}
                    </span>
                    {task.status === "completed" ? (
                      <Button variant="ghost" size="icon" disabled={busy}
                        aria-label={`打开 ${task.filename} 所在文件夹`} onClick={() => openFolder(task)}>
                        <FolderOpen size={15} />
                      </Button>
                    ) : task.status === "failed" ? (
                      <Button
                        size="sm"
                        aria-label={`重试 ${task.filename}`}
                        disabled={!connected || busy}
                        onClick={(e) => {
                          e.stopPropagation();
                          act(task, "resume");
                        }}
                      >
                        <RotateCcw size={13} />
                        <span className="collapsible-label">重试</span>
                      </Button>
                    ) : (
                      <Button
                        variant="ghost"
                        size="icon"
                        aria-label={`${resumable(task) ? "继续" : "暂停"} ${task.filename}`}
                        disabled={
                          !connected ||
                          busy ||
                          ["pausing", "cancelling"].includes(task.status)
                        }
                        onClick={(e) => {
                          e.stopPropagation();
                          act(task, resumable(task) ? "resume" : "pause");
                        }}
                      >
                        {resumable(task) ? <Play size={15} /> : <Pause size={15} />}
                      </Button>
                    )}
                  </div>
                  <ChevronRight
                    size={15}
                    className="task-detail-hint"
                    aria-hidden="true"
                  />
                </article>
              ))
            )}
          </div>
          {filter === "done" ? (
            <Pager
              page={history?.page ?? page}
              total={history?.total ?? 0}
              pageSize={pageSize}
              onPage={setPage}
              onPageSize={setPageSize}
              disabled={loading}
            />
          ) : (
            <Pager
              page={listPage}
              total={visibleTasks.length}
              pageSize={pageSize}
              onPage={setPage}
              onPageSize={setPageSize}
              unit="个任务"
              extra={
                counts.done > 0 && (
                  <button className="pager-link" onClick={() => changeFilter("done")}>
                    已完成 {counts.done} 个 →
                  </button>
                )
              }
            />
          )}
        </div>
        {selected && !wide && inspector(selected)}
      </div>
      </div>
      {wide && (
        <aside className="page-rail" aria-label="下载概览">
          {selected ? (
            inspector(selected)
          ) : (
            <QueueOverview
              visible={visible}
              tasks={tasks}
              onShowDone={() => changeFilter("done")}
            />
          )}
        </aside>
      )}
      </div>
    </section>
  );
});

/** 队列顶部的快速下载：附件链接直接加入队列，仓库地址转到新建下载挑选版本。 */
export function QuickDownload() {
  const { lastDirectory, connected } = useWorkspaceSelector((workspace) => ({
    lastDirectory: workspace.snapshot?.lastDirectory ?? null,
    connected: workspace.connected,
  }));
  const [text, setText] = useState("");
  const [directory, setDirectory] = useState<string | null>(null);
  const target = directory ?? lastDirectory;
  const { busy, run, active } = useJob();
  const animation = useOverlayMotion(POPOVER_VARIANTS);
  const [preview, setPreview] = useState<{ text: string; source: LinkSuggestion | null }>();
  const [extracted, setExtracted] = useState(false);
  const mixed = useMemo(() => mixedAddresses(text), [text]);
  const detected = preview?.text === text ? preview.source : undefined;
  useEffect(() => {
    if (!text.trim() || mixed) return;
    let stale = false;
    const timer = setTimeout(() => {
      recognizeSource(text).then(source => {
        if (!stale) setPreview({ text, source });
      }).catch(() => {
        if (!stale) setPreview({ text, source: null });
      });
    }, 100);
    return () => { stale = true; clearTimeout(timer); };
  }, [text, mixed]);
  const kind = !text.trim() ? "empty" : mixed ? "mixed" : detected?.kind ?? (detected === null ? "unknown" : "pending");
  const label = kind === "links" ? `${detected?.count} 个附件`
    : kind === "repository" ? "仓库 · 选版本"
    : kind === "mixed" ? "请分开输入" : "未识别";
  const submit = () =>
    run(async () => {
      const source = mixed ? null : detected === undefined ? await recognizeSource(text) : detected;
      const remaining = await quickDownload(source, target);
      if (remaining !== undefined && active.current) {
        setText(remaining);
        setExtracted(false);
      }
    });
  return (
    <div className="quick-download">
      <LinkIcon size={15} aria-hidden="true" />
      <textarea
        aria-label="快速下载"
        rows={1}
        placeholder="粘贴附件直链或 GitHub 仓库地址"
        value={text}
        disabled={busy}
        spellCheck={false}
        onChange={(event) => {
          setExtracted(false);
          setText(event.target.value);
        }}
        onPaste={(event) => {
          const raw = event.clipboardData.getData("text/plain").trim();
          if (mixedAddresses(raw)) return;
          pasteSource(event, value => {
            setExtracted(/\s/.test(raw) && raw.replaceAll("\r", "") !== value.trim());
            setText(value);
          });
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
            event.preventDefault();
            if (connected && text.trim()) submit();
          }
        }}
      />
      {kind === "links" && (
        <button
          className="quick-target"
          title={target ? `保存到 ${target}，点击更改` : "选择保存位置"}
          disabled={busy}
          onClick={() =>
            run(async () => {
              const path = await request<string | null>("chooseDirectory", {
                initial: target,
              });
              if (path && active.current) setDirectory(path);
            })
          }
        >
          <FolderOpen size={13} />
          <span>{target ? target.split(/[\\/]/).filter(Boolean).pop() : "选择位置"}</span>
        </button>
      )}
      <span className="quick-feedback" role="status">
        <AnimatePresence initial={false}>
          {kind === "empty" ? (
            <kbd className="kbd" key="paste" aria-hidden="true">Ctrl V</kbd>
          ) : kind !== "pending" && (
            <motion.span key={kind} {...animation} className="quick-badge" data-kind={kind}>
              {kind === "repository" ? <GitBranch size={13} /> : kind === "links" ? <LinkIcon size={13} /> : <TriangleAlert size={13} />}
              {detected && (extracted || (/\s/.test(text.trim()) && detected.source !== text.trim())) && "已提取 · "}
              {label}
            </motion.span>
          )}
        </AnimatePresence>
      </span>
      <Button
        size="sm"
        variant="default"
        disabled={busy || !connected || !text.trim()}
        onClick={submit}
      >
        {kind === "repository" ? "读取版本" : kind === "links" && target ? "立即下载" : "下载"}
      </Button>
    </div>
  );
}

interface InspectorProps {
  task: Task;
  busy: boolean;
  onAct(task: Task, action: string): void;
  onRedownload(task: Task): void;
  run(fn: () => Promise<unknown>): Promise<void>;
}

function TaskInspector({ closeRef, onClose, ...body }: InspectorProps & {
  closeRef: Ref<HTMLButtonElement>;
  onClose(): void;
}) {
  const selected = body.task;
  return (
    <aside
      className="inspector"
      id="task-inspector"
      aria-label="任务详情"
      onKeyDown={(event) => {
        if (event.key === "Escape" && !event.defaultPrevented) {
          event.stopPropagation();
          onClose();
        }
      }}
    >
      <div className="inspector-title">
        任务详情
        <span className={`status status-${selected.status}`}>
          {statusLabels[selected.status]}
        </span>
        <Button
          ref={closeRef}
          size="icon"
          variant="ghost"
          aria-label="收起任务详情"
          onClick={onClose}
        >
          <X size={17} />
        </Button>
      </div>
      <div style={{ display: "grid" }}>
        <AnimatePresence initial={false}>
          <InspectorBody key={selected.id} {...body} />
        </AnimatePresence>
      </div>
    </aside>
  );
}

function InspectorBody({
  task: selected, busy, onAct, onRedownload, run,
}: InspectorProps) {
  const confirm = useConfirm();
  const job = useWorkspaceSelector(s => s.installJobs?.find(j => j.taskId === selected.id));
  const diagnostics = useWorkspaceSelector(({ snapshot }) => snapshot?.diagnostics);
  const finished = terminal(selected.status);
  const present = useIsPresent();
  const reduced = useMotionDisabled();
  return (
    <motion.div
      ref={node => { if (node) node.inert = !present; }}
      style={{ gridArea: "1 / 1", minWidth: 0 }}
      initial={reduced ? false : { opacity: 0, y: 4 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0 }}
      transition={{ duration: reduced ? 0 : 0.12, ease: EASE_TIGHT }}
    >
      <div className="inspector-file">
        <h2>{selected.filename}</h2>
        <p>
          {selected.repository || "GitHub Release 附件"}
          {selected.tag && ` · ${selected.tag}`}
        </p>
      </div>
      <InstallStage job={job} />
      {selected.repository && <div className="inspector-actions">
        {job && <Button size="sm" onClick={() => openStoreApp(job.repository)}>在商店查看</Button>}
        <Button size="sm" onClick={() => openRepository(selected.repository!)}>仅下载 / 全部版本与附件</Button>
      </div>}
      {!finished && <TaskProgress task={selected} />}
      {!finished && (
        <div className="detail-stats">
          <div>
            <small>下载速度</small>
            <strong>{selected.speed ? `${bytes(selected.speed)}/s` : "—"}</strong>
          </div>
          <div>
            <small>预计剩余</small>
            <strong>{duration(selected.eta)}</strong>
          </div>
        </div>
      )}
      {selected.error && (
        <div className="detail-error">
          {failureText(selected)}
          {selected.failure?.action && <small>{selected.failure.action}</small>}
        </div>
      )}
      {selected.retryInfo && (
        <div className="detail-note">
          第 {selected.retryInfo.attempt}/{selected.retryInfo.maxAttempts} 次重试 ·{" "}
          {duration(selected.retryInfo.retryInMs / 1000)} 后
          <br />
          {selected.retryInfo.reason}
        </div>
      )}
      {selected.recoveryInfo && (
        <div className="detail-note">
          {selected.recoveryInfo.waitingForSlot
            ? "等待其他任务让出下载位置"
            : `${duration(selected.recoveryInfo.retryInMs / 1000)} 后尝试恢复网络`}{" "}
          · 剩余额度 {duration(selected.recoveryInfo.remainingMs / 1000)}
        </div>
      )}
      <dl className="details">
        <dt>保存位置</dt>
        <dd className="detail-copyable">
          <span className="break-all">{selected.finalPath ?? selected.directory}</span>
          <CopyButton
            disabled={busy}
            text={selected.finalPath ?? selected.directory}
            variant="ghost"
            size="icon"
            className="copy-inline"
            aria-label="复制保存位置"
          />
        </dd>
        <dt>大小</dt>
        <dd>{bytes(selected.total ?? selected.downloaded)}</dd>
        <dt>添加时间</dt>
        <dd>{date(selected.createdAt)}</dd>
        {selected.completedAt && (
          <>
            <dt>完成时间</dt>
            <dd>{date(selected.completedAt)}</dd>
          </>
        )}
        <dt>校验状态</dt>
        <dd>{verificationLabels[selected.verification] || selected.verification}</dd>
        <dt>已用时间</dt>
        <dd>
          {selected.elapsedIsPartial ? "至少 " : ""}
          {duration(selected.elapsedMs == null ? null : selected.elapsedMs / 1000)}
        </dd>
        {!finished && (
          <>
            <dt>下载线路</dt>
            <dd>
              <Select
                aria-label="任务下载线路"
                value={selected.preferredRoute || ""}
                disabled={busy}
                onValueChange={(next) => {
                  const route = next || null;
                  run(async () => {
                    const restart = selected.downloaded > 0;
                    if (
                      restart &&
                      !(await confirm(
                        "切换线路并重新下载？",
                        `新线路将从头下载 ${bytes(selected.total)}，不拼接旧线路的分片。`,
                        "换线重下",
                      ))
                    )
                      return;
                    await request("route", { id: selected.id, route, restart });
                  });
                }}
                options={[{ value: "", label: "自动选择" }, ...routeOptions({ diagnostics: diagnostics ?? [] }).map(({ id, name }) => ({ value: id, label: name }))]}
              />
            </dd>
          </>
        )}
      </dl>
      {selected.routeSuggestion && (
        <div className="route-suggestion">
          <strong>
            <Zap size={15} />
            有更快的线路
          </strong>
          <p>
            {selected.routeSuggestion.routeName} · 预计{" "}
            {duration(selected.routeSuggestion.suggestedSeconds)}，需要重下{" "}
            {bytes(selected.routeSuggestion.restartBytes)}。
          </p>
          <div>
            <Button
              size="sm"
              disabled={busy}
              onClick={() =>
                run(async () => {
                  if (
                    await confirm(
                      "使用建议线路？",
                      "将重新检测线路并从头下载，已有文件不会被覆盖。",
                      "换线重下",
                    )
                  )
                    await request("suggestion", {
                      id: selected.id,
                      suggestionId: selected.routeSuggestion!.id,
                      apply: true,
                    });
                })
              }
            >
              换线重下
            </Button>
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() =>
                run(() =>
                  request("suggestion", {
                    id: selected.id,
                    suggestionId: selected.routeSuggestion!.id,
                    apply: false,
                  }),
                )
              }
            >
              继续当前线路
            </Button>
          </div>
        </div>
      )}
      {!!selected.routeFailures?.length && (
        <details className="detail-note">
          <summary>线路失败详情</summary>
          {selected.routeFailures.map((f, i) => (
            <p key={i}>
              {f.routeName}：{f.message}
            </p>
          ))}
        </details>
      )}
      {selected.status === "queued" && (
        <div className="queue-order">
          {(
            [
              ["up", "提前", <ArrowUp size={13} key="up" />],
              ["down", "延后", <ArrowDown size={13} key="down" />],
              ["top", "优先下载", null],
            ] as const
          ).map(([direction, label, icon]) => (
            <Button
              key={direction}
              size="sm"
              disabled={busy}
              onClick={() =>
                run(() => request("reorder", { id: selected.id, direction }))
              }
            >
              {icon}
              {label}
            </Button>
          ))}
        </div>
      )}
      <div className="inspector-actions">
        <Button
          disabled={busy}
          onClick={() =>
            run(() => request("openDirectory", { taskId: selected.id }))
          }
        >
          <FolderOpen size={14} />
          打开文件夹
        </Button>
        {finished ? (
          <Button disabled={busy} onClick={() => onRedownload(selected)}>
            <RotateCcw size={14} />
            重新下载
          </Button>
        ) : (
          <CopyButton disabled={busy} text={selected.url} label="复制链接" />
        )}
        <Button
          variant="ghost"
          className="danger-text"
          disabled={busy || ["pausing", "cancelling"].includes(selected.status)}
          onClick={() => onAct(selected, finished ? "remove" : "cancel")}
        >
          <X size={14} />
          {finished ? "移除记录" : "取消下载"}
        </Button>
      </div>
    </motion.div>
  );
}
