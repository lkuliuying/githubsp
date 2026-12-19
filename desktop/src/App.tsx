import { useEffect, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  ArrowDownToLine,
  Bell,
  Check,
  Minus,
  Moon,
  Square,
  Star,
  Sun,
  X,
} from "lucide-react";
import {
  connect,
  dismissMessage,
  navigate,
  request,
  useWorkspaceSelector,
} from "./lib/api";
import { Navigation } from "./components/Navigation";
import { ClipboardPrompt } from "./components/ClipboardPrompt";
import { TooltipHost } from "./components/Tooltip";
import { setThemeMode, useAppearance } from "./lib/appearance";
import { PageHost } from "./components/PageHost";
import { Button } from "./components/ui/button";
import { Busy, useConfirm, useJob, useReducedMotion } from "./components/common";
import { Queue } from "./views/Queue";
import { NewDownload } from "./views/NewDownload";
import { MySoftware } from "./views/MySoftware";
import { hasUnsavedSettings, Settings } from "./views/Settings";

const pages = {
  software: MySoftware,
  queue: Queue,
  new: NewDownload,
  settings: Settings,
};
export function App() {
  const { info, view, connected, error, message, entries, reduceMotion, closeToTray, clipboardDetect, hasSnapshot } =
    useWorkspaceSelector(({ snapshot, info, view, connected, error, message }) => ({
      info, view, connected, error, message,
      entries: snapshot?.notices,
      reduceMotion: snapshot?.settings.reduceMotion,
      closeToTray: snapshot?.settings.closeToTray,
      clipboardDetect: snapshot?.settings.clipboardDetect,
      hasSnapshot: !!snapshot,
    }));
  const { dark } = useAppearance();
  const [notices, showNotices] = useState(false);
  const reduced = useReducedMotion(!!reduceMotion || !!info?.systemReduceMotion);
  useEffect(() => {
    if (!notices) return;
    const outside = (event: PointerEvent) => {
      if (!(event.target instanceof Element && event.target.closest(".notice-panel, [aria-controls=notice-panel]")))
        showNotices(false);
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      showNotices(false);
      document.querySelector<HTMLElement>("[aria-controls=notice-panel]")?.focus();
    };
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("keydown", escape);
    };
  }, [notices]);
  useEffect(() => showNotices(false), [view]);
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    if (!isTauri()) return;
    const window = getCurrentWindow();
    const sync = () =>
      void window.isMaximized().then(setMaximized, () => undefined);
    sync();
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void window.onResized(sync).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);
  const [connectionAttempt, setConnectionAttempt] = useState(0);
  const confirm = useConfirm();
  const { run } = useJob();
  useEffect(() => {
    const controller = new AbortController();
    void connect(controller.signal);
    return () => controller.abort();
  }, [connectionAttempt]);
  useEffect(() => {
    if (!message || message.kind === "error") return;
    const timer = setTimeout(dismissMessage, 6000);
    return () => clearTimeout(timer);
  }, [message]);
  useEffect(() => {
    const keydown = (event: KeyboardEvent) => {
      if (
        (event.ctrlKey || event.metaKey) &&
        event.key.toLowerCase() === "n" &&
        !event.isComposing
      ) {
        if (document.querySelector('[role="dialog"]')) return;
        event.preventDefault();
        navigate("new");
      }
    };
    document.addEventListener("keydown", keydown);
    return () => document.removeEventListener("keydown", keydown);
  }, []);
  return (
    <div className="app-shell">
      <Navigation reduced={reduced} />
      <main className="main-workspace">
        <div className="titlebar" data-tauri-drag-region>
          <div id="page-header-slot" data-tauri-drag-region />
          <div className="window-tools">
            <Button
              variant="ghost"
              size="icon"
              aria-label={dark ? "切换浅色主题" : "切换深色主题"}
              onClick={() => setThemeMode(dark ? "light" : "dark")}
            >
              {dark ? <Sun size={15} /> : <Moon size={15} />}
            </Button>
            <Button
              variant="ghost"
              size="icon"
              aria-label="通知"
              aria-expanded={notices}
              aria-controls="notice-panel"
              aria-haspopup="dialog"
              onClick={() => showNotices(!notices)}
            >
              <Bell size={15} />
              {!!entries?.length && <i className="notification-dot" />}
            </Button>
            <span className="titlebar-separator" />
            {isTauri() && (
              <>
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label="最小化"
                  onClick={() => run(() => getCurrentWindow().minimize())}
                >
                  <Minus size={15} />
                </Button>
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={maximized ? "还原" : "最大化"}
                  onClick={() => run(() => getCurrentWindow().toggleMaximize())}
                >
                  <Square size={12} />
                </Button>
                <Button
                  variant="ghost"
                  size="icon"
                  className="window-close"
                  aria-label={
                    closeToTray ? "关闭到托盘" : "退出"
                  }
                  onClick={() =>
                    run(async () => {
                      if (
                        !closeToTray && hasUnsavedSettings() &&
                        !(await confirm(
                          "关闭前放弃未保存的设置？",
                          "下载进度仍会保存；未保存的设置更改会丢失。",
                          "继续关闭",
                        ))
                      )
                        return;
                      await request("close");
                    })
                  }
                >
                  <X size={16} />
                </Button>
              </>
            )}
          </div>
        </div>
        {error && (
          <div className="connection-banner" role="status">
            {error}
            <button
              onClick={() => {
                setConnectionAttempt((value) => value + 1);
              }}
            >
              重新连接
            </button>
          </div>
        )}
        <ClipboardPrompt
          enabled={hasSnapshot && clipboardDetect !== false}
        />
        {!hasSnapshot && isTauri() && !error ? (
          <Busy text="正在连接…" />
        ) : (
          <PageHost view={view} pages={pages} />
        )}
      </main>
      <TooltipHost />
      {message && (
        <div
          className={`toast toast-${message.kind}`}
          role={message.kind === "error" ? "alert" : "status"}
        >
          <span>{message.text}</span>
          <Button
            size="icon"
            variant="ghost"
            aria-label="关闭消息"
            onClick={dismissMessage}
          >
            <X size={15} />
          </Button>
          {message.restartRequired && (
            <Button size="sm" onClick={() => run(() => request("restart"))}>
              重新启动
            </Button>
          )}
        </div>
      )}
      {notices && (
        <aside className="notice-panel" id="notice-panel" role="dialog" aria-label="通知">
          <header>
            <h2>通知</h2>
            <Button
              variant="ghost"
              size="icon"
              aria-label="关闭通知"
              onClick={() => showNotices(false)}
            >
              <X size={16} />
            </Button>
          </header>
          {entries?.length ? (
            <>
              <div className="notice-list">
                {entries.map((notice) => (
                  <button
                    key={notice.id}
                    onClick={() => {
                      navigate(
                        notice.kind === "favorite_updated"
                          ? "software"
                          : "queue",
                      );
                      showNotices(false);
                    }}
                  >
                    <span className="notice-icon">
                      {notice.kind === "favorite_updated" ? (
                        <Star size={17} />
                      ) : (
                        <ArrowDownToLine size={17} />
                      )}
                    </span>
                    <div>
                      <strong>{notice.message}</strong>
                      <small>
                        {new Date(notice.createdAt).toLocaleString("zh-CN")}
                      </small>
                    </div>
                  </button>
                ))}
              </div>
              <Button
                variant="ghost"
                disabled={!connected}
                onClick={() => run(() => request("acknowledge"))}
              >
                <Check size={14} />
                清除通知
              </Button>
            </>
          ) : (
            <p className="muted">暂时没有新通知</p>
          )}
        </aside>
      )}
    </div>
  );
}
