import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useRef, useSyncExternalStore } from "react";
import type { Bootstrap, Snapshot, InstalledApp, InstallJob, StoreIndexResponse } from "./model";

export type View = "store" | "queue" | "new" | "software" | "settings";

export type Message = {
  id: number;
  text: string;
  kind: "error" | "success" | "info";
  restartRequired?: boolean;
};

export interface WorkspaceState {
  info: Bootstrap | null;
  snapshot: Snapshot | null;
  error: string | null;
  message: Message | null;
  view: View;
  connected: boolean;
  storeData: StoreIndexResponse | null;
  storeError: string | null;
  installJobs: InstallJob[];
  installedApps: InstalledApp[];
}

const initialState: WorkspaceState = {
  storeData: null,
  storeError: null,
  installJobs: [],
  installedApps: [],
  info: null,
  snapshot: null,
  error: null,
  message: null,
  view: "queue",
  connected: false,
};

let state = initialState;
let navigated = false;
let catalogRevision = 0;
let installedRevision = 0;

const listeners = new Set<() => void>();

function update(next: Partial<WorkspaceState>) {
  state = { ...state, ...next };
  listeners.forEach((fn) => fn());
}

function subscribe(fn: () => void) {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}

export function shallowEqual<T>(a: T, b: T): boolean {
  if (Object.is(a, b)) return true;
  if (
    typeof a !== "object" ||
    a === null ||
    typeof b !== "object" ||
    b === null
  )
    return false;
  const keysA = Object.keys(a as Record<string, unknown>);
  const keysB = Object.keys(b as Record<string, unknown>);
  if (keysA.length !== keysB.length) return false;
  for (const key of keysA) {
    if (
      !Object.prototype.hasOwnProperty.call(b, key) ||
      !Object.is(
        (a as Record<string, unknown>)[key],
        (b as Record<string, unknown>)[key],
      )
    )
      return false;
  }
  return true;
}

export const useWorkspace = () =>
  useSyncExternalStore(subscribe, () => state);

/** 切片订阅：仅当选中字段在 equal 意义下变化时才触发组件重渲染，避免 4 Hz 进度推送波及隐藏页面。 */
export function useWorkspaceSelector<T>(
  selector: (workspace: WorkspaceState) => T,
  equal: (previous: T, next: T) => boolean = shallowEqual,
): T {
  const cached = useRef<{ initialized: boolean; value: T }>({
    initialized: false,
    value: undefined as T,
  });
  return useSyncExternalStore(subscribe, () => {
    const next = selector(state);
    if (cached.current.initialized && equal(cached.current.value, next)) {
      return cached.current.value;
    }
    cached.current = { initialized: true, value: next };
    return next;
  });
}

const navigationBlocks = new Set<symbol>();
let pendingView: View | null = null;

export function navigate(view: View) {
  navigated = true;
  if (navigationBlocks.size) {
    pendingView = view;
    return;
  }
  if (state.view !== view) update({ view });
}

export function blockNavigation() {
  const token = Symbol();
  navigationBlocks.add(token);
  return () => {
    navigationBlocks.delete(token);
    if (!navigationBlocks.size && pendingView) {
      const next = pendingView;
      pendingView = null;
      navigate(next);
    }
  };
}

function isFatalRestartMessage(text: string) {
  return /服务已停止|迁移未完成|保存进度失败/.test(text);
}

export const notify = (
  text: string,
  kind: Message["kind"] = "info",
  restartRequired?: boolean,
) =>
  update({
    message: {
      id: Date.now(),
      text,
      kind,
      restartRequired:
        restartRequired ?? (kind === "error" && isFatalRestartMessage(text)),
    },
  });

export const dismissMessage = () => update({ message: null });

// 推送经 JSON 反序列化后引用都会改变。只比较非任务数据，复用未变的切片。
function sameJson(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const left = a as Record<string, unknown>;
  const right = b as Record<string, unknown>;
  const keys = Object.keys(left);
  return (
    keys.length === Object.keys(right).length &&
    keys.every((key) => sameJson(left[key], right[key]))
  );
}

export function acceptSnapshot(snapshot: Snapshot) {
  // 初始请求和推送可能交错，旧修订或重复修订不覆盖当前状态，避免无效广播。
  if (!state.snapshot || snapshot.revision > state.snapshot.revision) {
    const previous = state.snapshot;
    if (previous) {
      const reuse = <K extends keyof Snapshot>(key: K) =>
        sameJson(previous[key], snapshot[key]) ? previous[key] : snapshot[key];
      update({
        snapshot: {
          ...snapshot,
          settings: reuse("settings"),
          favorites: reuse("favorites"),
          watchState: reuse("watchState"),
          notices: reuse("notices"),
          diagnostics: reuse("diagnostics"),
          checking: reuse("checking"),
        },
      });
    } else update({ snapshot });
  }
}

/** 仅用于测试重置外部 store。 */
export function resetWorkspaceForTests() {
  state = initialState;
  navigated = false;
  catalogRevision++;
  installedRevision++;
  navigationBlocks.clear();
  pendingView = null;
}

export async function request<T = unknown>(
  type: string,
  args: Record<string, unknown> = {},
): Promise<T> {
  if (!isTauri())
    throw new Error("这是浏览器预览。请运行桌面版以访问本地任务。");
  const value = await invoke<T>("dispatch", { request: { type, ...args } });
  const snapshot = value as Partial<Snapshot> | null;
  if (
    snapshot &&
    typeof snapshot.revision === "number" &&
    Array.isArray(snapshot.tasks)
  )
    acceptSnapshot(snapshot as Snapshot);
  const nested = (value as { snapshot?: Snapshot } | null)?.snapshot;
  if (
    nested &&
    typeof nested.revision === "number" &&
    Array.isArray(nested.tasks)
  )
    acceptSnapshot(nested);
  return value;
}

export async function refreshInstalledApps() {
  const revision = ++installedRevision;
  try {
    const installedApps = await request<InstalledApp[]>("installedApps");
    if (revision === installedRevision) update({ installedApps });
  } catch (error) {
    if (revision === installedRevision) notify(String(error), "error");
  }
}

function acceptJobs(installJobs: InstallJob[]) {
  const completed = installJobs.some(job => job.stage === "completed" &&
    !state.installJobs.some(old => old.taskId === job.taskId && old.stage === job.stage && old.updatedAt === job.updatedAt));
  update({ installJobs });
  if (completed) void refreshInstalledApps();
}

export async function refreshStore(forceRefresh = false, signal?: AbortSignal) {
  const revision = ++catalogRevision;
  const before = installedRevision;
  const jobs = state.installJobs;
  try {
    const storeData = await request<StoreIndexResponse>("storeIndex", { forceRefresh });
    if (signal?.aborted || revision !== catalogRevision) return;
    // 刷新目录可能耗时很长，期间的安装事件优先。
    update({
      storeData, storeError: storeData.refreshError,
      ...(before === installedRevision && { installedApps: storeData.installedApps }),
      ...(jobs === state.installJobs && { installJobs: storeData.installJobs }),
    });
    return storeData;
  } catch (error) {
    if (!signal?.aborted && revision === catalogRevision) update({ storeError: String(error) });
  }
}

export async function connect(signal: AbortSignal) {
  if (!isTauri()) {
    update({
      error:
        "浏览器预览 · 本地数据尚未连接。通过 pnpm desktop 启动完整桌面版。",
    });
    return () => {};
  }
  const disposers: (() => void)[] = [];
  const dispose = () => disposers.splice(0).forEach((fn) => fn());
  signal.addEventListener("abort", dispose, { once: true });
  const register = (fn: () => void) => {
    if (signal.aborted) fn();
    else disposers.push(fn);
  };
  try {
    register(
      await listen<Snapshot>("workspace-state", (event) =>
        acceptSnapshot(event.payload),
      ),
    );
    register(
      await listen<string>("workspace-error", (event) =>
        notify(event.payload, "error"),
      ),
    );
    register(
      await listen<View>("workspace-navigate", (event) =>
        navigate(event.payload),
      ),
    );
    if (signal.aborted) return dispose;
    register(await listen<InstallJob[]>("store-install-state", event => {
      if (!signal.aborted) acceptJobs(event.payload);
    }));
    if (signal.aborted) return dispose;
    const info = await invoke<Bootstrap>("dispatch", {
      request: { type: "bootstrap" },
    });
    if (signal.aborted) return dispose;
    const nextSnapshot =
      !state.snapshot || info.snapshot.revision > state.snapshot.revision
        ? info.snapshot
        : state.snapshot;
    const start = nextSnapshot.settings.store?.defaultStartView;
    const view = state.info || navigated ? state.view :
      start || (info.hasExistingUsage === false ? "store" : "queue");
    update({ info, snapshot: nextSnapshot, connected: true, error: null, view });
    let syncing = false;
    const syncJobs = async () => {
      if (syncing || signal.aborted) return;
      syncing = true;
      const previous = state.installJobs;
      try {
        const jobs = await request<InstallJob[]>("installJobs");
        if (!signal.aborted && previous === state.installJobs) acceptJobs(jobs);
      } catch (error) {
        if (!signal.aborted) notify(String(error), "error");
      } finally {
        syncing = false;
      }
    };
    const onVisible = () => {
      if (document.visibilityState === "visible") void syncJobs();
    };
    register(await listen("window-activated", syncJobs));
    if (signal.aborted) return dispose;
    document.addEventListener("visibilitychange", onVisible);
    register(() => document.removeEventListener("visibilitychange", onVisible));
    window.addEventListener("focus", syncJobs);
    register(() => window.removeEventListener("focus", syncJobs));
    void syncJobs();
    void refreshStore(false, signal);
  } catch (error) {
    dispose();
    if (!signal.aborted) update({ error: String(error), connected: false });
  }
  return () => {
    signal.removeEventListener("abort", dispose);
    dispose();
  };
}
