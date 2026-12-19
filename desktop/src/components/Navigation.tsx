import { Fragment, memo } from "react";
// 侧边栏滑块的弹簧动画在 useSpringThumb 里，改编自 yetone/magpie（MIT），见 THIRD_PARTY_NOTICES.md。
import {
  Download,
  Plus,
  Search,
  LayoutGrid,
  Store,
  Settings,
} from "lucide-react";
import { navigate, useWorkspaceSelector } from "@/lib/api";
import { useSpringThumb } from "@/lib/useSpringThumb";
import { RollingNumber } from "@/components/RollingNumber";
import { activeTask, bytes, terminal, unread } from "@/lib/model";
import { AnimatePresence, motion } from "motion/react";
import { BANNER_VARIANTS, useOverlayMotion } from "@/lib/motion";
import icon from "@/assets/app-icon.svg";

function Activity() {
  const animation = useOverlayMotion(BANNER_VARIANTS);
  const { activeCount, speed } = useWorkspaceSelector(({ snapshot }) => ({
    activeCount: snapshot?.tasks.filter(activeTask).length ?? 0,
    speed: snapshot?.tasks.reduce((sum, task) => sum + task.speed, 0) ?? 0,
  }));
  return (
    <AnimatePresence>
      {(activeCount > 0 || speed > 0) && (
        <motion.button
          {...animation}
          type="button"
          className="sidebar-activity"
          onClick={() => navigate("queue")}
        >
          <span>
            <strong><i className="live-dot" data-active={activeCount > 0 || undefined} />{bytes(speed)}/s</strong>
            <small>{activeCount} 个进行中</small>
          </span>
        </motion.button>
      )}
    </AnimatePresence>
  );
}

export const navigationItems = [
  { view: "store", label: "发现商店", icon: Store },
  { view: "queue", label: "下载队列", icon: Download },
  { view: "new", label: "新建下载", icon: Plus },
  { view: "software", label: "我的软件", icon: LayoutGrid },
  { view: "settings", label: "设置", icon: Settings },
] as const;

export const Navigation = memo(function Navigation({ reduced, onSearch }: { reduced: boolean; onSearch(): void }) {
  const { view, unfinished, updates } = useWorkspaceSelector((workspace) => {
    const snap = workspace.snapshot;
    return {
      view: workspace.view,
      unfinished: snap
        ? snap.tasks.filter((task) => !terminal(task.status)).length
        : 0,
      updates: snap
        ? snap.favorites.filter((favorite) => unread(snap, favorite)).length
        : 0,
    };
  });
  const { root, thumb } = useSpringThumb<HTMLElement>(view, {
    axis: "y",
    selector: ":scope > .active",
    reduced,
  });
  return (
    <aside className="sidebar">
      <div className="sidebar-brand" data-tauri-drag-region="deep">
        <img src={icon} alt="" width="22" height="22" draggable={false} />
        GitHubSP
      </div>
      <button type="button" className="command-trigger" onClick={onSearch}
        aria-haspopup="dialog" aria-keyshortcuts="Control+k Meta+k" aria-label="搜索或命令">
        <Search size={15} />
        <span>搜索<span>或命令</span></span>
        <kbd className="kbd">Ctrl K</kbd>
      </button>
      <nav aria-label="主导航" ref={root}>
        <span className="nav-top-hl" ref={thumb} aria-hidden="true" />
        {navigationItems.map(({ view: key, label, icon: Icon }) => (
          <Fragment key={key}>
            {key === "settings" && <Activity />}
            <button
              data-view={key}
              data-tooltip={key === "new" ? "新建下载 (Ctrl+N)" : undefined}
              aria-current={view === key ? "page" : undefined}
              className={`nav-item ${view === key ? "active" : ""} ${key === "settings" ? "nav-settings" : ""}`}
              onClick={() => navigate(key)}
            >
              <Icon size={16} strokeWidth={1.6} />
              <span>{label}</span>
              {key === "queue" && unfinished > 0 && (
                <small>
                  <RollingNumber value={unfinished} />
                </small>
              )}
              {key === "software" && updates > 0 && (
                <small>
                  <RollingNumber value={updates} />
                </small>
              )}
            </button>
          </Fragment>
        ))}
      </nav>
    </aside>
  );
});
