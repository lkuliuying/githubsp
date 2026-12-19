import { memo } from "react";
// 侧边栏滑块的弹簧动画在 useSpringThumb 里，改编自 yetone/magpie（MIT），见 THIRD_PARTY_NOTICES.md。
import {
  Download,
  Plus,
  LayoutGrid,
  Settings,
} from "lucide-react";
import { navigate, useWorkspaceSelector } from "@/lib/api";
import { useSpringThumb } from "@/lib/useSpringThumb";
import { RollingNumber } from "@/components/RollingNumber";
import { unread } from "@/lib/model";

const items = [
  { view: "queue", label: "下载队列", icon: Download },
  { view: "new", label: "新建下载", icon: Plus },
  { view: "software", label: "我的软件", icon: LayoutGrid },
  { view: "settings", label: "设置", icon: Settings },
] as const;

export const Navigation = memo(function Navigation({ reduced }: { reduced: boolean }) {
  const { view, unfinished, updates } = useWorkspaceSelector((workspace) => {
    const snap = workspace.snapshot;
    return {
      view: workspace.view,
      unfinished: snap
        ? snap.tasks.filter(
            (task) => !["completed", "cancelled"].includes(task.status),
          ).length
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
      <nav aria-label="主导航" ref={root}>
        <span className="nav-top-hl" ref={thumb} aria-hidden="true" />
        {items.map(({ view: key, label, icon: Icon }) => (
          <button
            key={key}
            data-view={key}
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
        ))}
      </nav>
    </aside>
  );
});
