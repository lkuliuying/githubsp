import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useRef, useSyncExternalStore } from "react";
import type { Bootstrap, Snapshot } from "./model";

export type View = "queue" | "new" | "software" | "settings";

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
}

let state: WorkspaceState = {
  info: null,
  snapshot: null,
  error: null,
  message: null,
  view: "queue",
  connected: false,
};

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

export function acceptSnapshot(snapshot: Snapshot) {
  // 初始请求和推送可能交错，旧修订或重复修订不覆盖当前状态，避免无效广播。
  if (!state.snapshot || snapshot.revision > state.snapshot.revision) {
    update({ snapshot });
  }
}

/** 仅用于测试重置外部 store。 */
export function resetWorkspaceForTests() {
  state = {
    info: null,
    snapshot: null,
    error: null,
    message: null,
    view: "queue",
    connected: false,
  };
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
    const info = await invoke<Bootstrap>("dispatch", {
      request: { type: "bootstrap" },
    });
    if (signal.aborted) return dispose;
    const nextSnapshot =
      !state.snapshot || info.snapshot.revision > state.snapshot.revision
        ? info.snapshot
        : state.snapshot;
    update({ info, snapshot: nextSnapshot, connected: true, error: null });
  } catch (error) {
    dispose();
    if (!signal.aborted) update({ error: String(error), connected: false });
  }
  return () => {
    signal.removeEventListener("abort", dispose);
    dispose();
  };
}
