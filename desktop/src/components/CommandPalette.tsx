import { Fragment, useLayoutEffect, useRef, useState } from "react";
import { AnimatePresence, motion, useIsPresent } from "motion/react";
import {
  Check, ClipboardPaste, FileDown, Gauge, Moon, Pause, Play, Plus,
  RefreshCw, Search, Star, Sun, type LucideIcon,
} from "lucide-react";
import { navigate, notify, request, useWorkspaceSelector } from "@/lib/api";
import { ACCENTS, setAccent, setThemeMode, useAppearance, type Accent } from "@/lib/appearance";
import { running, terminal } from "@/lib/model";
import { EASE_TIGHT, transitionThemeWithCircle } from "@/lib/motion";
import { openRepository, openStoreApp } from "@/lib/navigation";
import { settingsTabs } from "@/views/Settings";
import { navigationItems } from "./Navigation";

interface Command {
  title: string;
  keywords: string;
  icon?: LucideIcon;
  shortcut?: string;
  swatch?: Accent;
  run(): void;
}

function settings(target: (typeof settingsTabs)[number][0] | "speed") {
  navigate("settings");
  // 首次进入时等设置页挂载后再选中分类。
  requestAnimationFrame(() => window.dispatchEvent(new CustomEvent("githubsp:settings", { detail: target })));
}

function dispatch(type: string, args: Record<string, unknown>) {
  void request(type, args).catch(error => notify(String(error), "error"));
}

type Props = { open: boolean; onClose(): void; reduced: boolean };

export function CommandPalette({ open, onClose, reduced }: Props) {
  const pending = useRef<Command | null>(null);
  return (
    <AnimatePresence onExitComplete={() => {
      pending.current?.run();
      pending.current = null;
    }}>
      {open && <Panel key="commands" reduced={reduced} close={command => {
        pending.current = command ?? null;
        onClose();
      }} />}
    </AnimatePresence>
  );
}

function Panel({ close, reduced }: { close(command?: Command): void; reduced: boolean }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const selected = useRef<HTMLButtonElement>(null);
  const present = useIsPresent();
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const { dark, accent } = useAppearance();
  const { tasks, favorites, connected, checking, apps } = useWorkspaceSelector(({ snapshot, connected, storeData }) => ({
    apps: storeData?.index.apps,
    tasks: snapshot?.tasks, favorites: snapshot?.favorites, connected, checking: snapshot?.checking?.active,
  }));
  useLayoutEffect(() => {
    const element = dialog.current!;
    const previous = document.activeElement;
    element.showModal();
    input.current?.focus();
    return () => {
      element.close();
      if (previous instanceof HTMLElement && previous.isConnected)
        previous.focus({ preventScroll: true });
    };
  }, []);

  const actions: Command[] = [
    { title: "新建下载", keywords: "new download xinjian xiazai xjxz 添加", icon: Plus,
      shortcut: "Ctrl N", run: () => navigate("new") },
    { title: "粘贴剪贴板链接下载", keywords: "paste clipboard zhantie jiantieban lianjie xiazai", icon: ClipboardPaste,
      shortcut: "Ctrl V", run: () => window.dispatchEvent(new Event("githubsp:paste")) },
  ];
  if (connected && favorites?.length && !checking)
    actions.push({ title: "检查全部软件更新", keywords: "check updates jiancha quanbu ruanjian gengxin 刷新", icon: RefreshCw,
      run: () => dispatch("favoriteCheck", { repository: null }) });
  if (connected && tasks?.some(t => t.status === "paused" || t.status === "failed"))
    actions.push({ title: "全部继续", keywords: "resume play quanbu jixu 恢复", icon: Play,
      run: () => dispatch("batchAction", { action: "resume" }) });
  if (connected && tasks?.some(t => running(t.status) || t.status === "queued"))
    actions.push({ title: "全部暂停", keywords: "pause quanbu zanting", icon: Pause,
      run: () => dispatch("batchAction", { action: "pause" }) });
  actions.push(
    { title: "线路测速", keywords: "线路检测 网络 speed test route xianlu cesu", icon: Gauge, run: () => settings("speed") },
    { title: dark ? "切换浅色主题" : "切换深色主题", keywords: "theme light dark zhuti shense qianse 外观", icon: dark ? Sun : Moon,
      run: () => transitionThemeWithCircle(document.querySelector(".command-trigger"), () => setThemeMode(dark ? "light" : "dark"), reduced) },
    ...ACCENTS.map(([swatch, label], i) => ({
      title: `切换主题色 · ${label}`, swatch, keywords: `accent color zhuti ${swatch} ${["lanse","qinglv","zise","shimo"][i]}`,
      run: () => setAccent(swatch),
    })),
  );
  const aliases = {
    store: "faxian shangdian", installation: "anzhuang",
    queue: "xiazai duilie", new: "xinjian xiazai", software: "wode ruanjian 关注", settings: "shezhi 偏好",
    general: "tongyong", downloads: "xiazai", network: "wangluo", updates: "guanzhu gengxin",
    agent: "jieru", data: "shuju beifen backup", about: "guanyu",
  };
  const pages: Command[] = [
    ...navigationItems.map(({ label, view, icon }) => ({
      title: label, icon, keywords: `${view} ${aliases[view]}`,
      run: () => navigate(view),
    })),
    ...settingsTabs.filter(([tab]) => tab !== "about").map(([tab, label, icon]) => ({
      title: `设置 · ${label}`, icon, keywords: `${tab} shezhi ${aliases[tab]}`,
      run: () => settings(tab),
    })),
  ];
  const groups: [string, Command[]][] = [
    ["快捷操作", actions],
    ["前往页面", pages],
    ["发现商店", (query.trim() ? apps ?? [] : []).map(app => ({
      title: app.name, keywords: [app.tagline, app.summary, app.repository, ...app.tags].join(" "),
      icon: Star, run: () => openStoreApp(app.id),
    }))],
    ["我的软件", (favorites ?? []).map(({ repository }) => ({
      title: repository, keywords: "repo 关注", icon: Star, run: () => openRepository(repository),
    }))],
    ["下载任务", (tasks ?? []).filter(t => !terminal(t.status)).map(task => ({
      title: task.filename, keywords: task.repository ?? "", icon: FileDown, run: () => navigate("queue"),
    }))],
  ];
  const words = query.toLowerCase().trim().split(/\s+/);
  const results = groups.flatMap(([group, commands]) => commands.filter(command => {
    const text = `${command.title} ${command.keywords}`.toLowerCase();
    return words.every(word => text.includes(word) || text.replaceAll(" ", "").includes(word));
  }).map(command => ({ ...command, group })));
  const current = Math.min(index, results.length - 1);
  useLayoutEffect(() => {
    selected.current?.scrollIntoView({ block: "nearest" });
  }, [current, query]);

  return (
    <dialog ref={dialog} className="command-overlay" aria-label="命令面板" role="dialog" aria-modal="true"
      onCancel={event => { event.preventDefault(); if (present) close(); }}
      onClick={event => { if (present && event.target === event.currentTarget) close(); }}>
      <motion.div className="command-panel"
        initial={reduced ? false : { opacity: 0, scale: 0.975, y: -6 }}
        animate={{ opacity: 1, scale: 1, y: 0 }}
        transition={{ duration: reduced ? 0 : 0.16, ease: EASE_TIGHT }}
        exit={reduced ? undefined : { opacity: 0, scale: 0.985, y: -3, transition: { duration: 0.12, ease: EASE_TIGHT } }}>
        <div className="command-search">
          <Search size={19} />
          <input ref={input} role="combobox" aria-label="搜索或命令" aria-expanded="true"
            aria-controls="command-list" aria-autocomplete="list" autoComplete="off"
            aria-activedescendant={current >= 0 ? `command-${current}` : undefined}
            placeholder="搜索命令、软件或下载任务…" value={query}
            onChange={event => { setQuery(event.target.value); setIndex(0); }}
            onKeyDown={event => {
              if (event.nativeEvent.isComposing || !present) return;
              if (event.key === "Escape") {
                event.preventDefault();
                close();
              } else if (event.key === "Enter" && current >= 0) {
                event.preventDefault();
                close(results[current]);
              } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                event.preventDefault();
                const count = results.length;
                if (count) setIndex((current + (event.key === "ArrowDown" ? 1 : -1) + count) % count);
              }
            }} />
        </div>
        <div id="command-list" role="listbox" aria-label="命令">
          {results.map(({ title, group, icon: Icon, shortcut, swatch }, i) => (
            <Fragment key={i}>
              {group !== results[i - 1]?.group && <h3>{group}</h3>}
              <button type="button" id={`command-${i}`} role="option" aria-selected={i === current}
                ref={i === current ? selected : undefined} tabIndex={-1}
                onMouseDown={event => event.preventDefault()}
                onMouseMove={() => setIndex(i)} onClick={() => present && close(results[i])}>
                {Icon ? <Icon size={16} /> : <i data-swatch={swatch} />}
                <span>{title}</span>
                {shortcut && <kbd className="kbd">{shortcut}</kbd>}
                {swatch === accent && <Check size={15} aria-label="当前主题色" />}
              </button>
            </Fragment>
          ))}
          {!results.length && <p role="status">没有匹配的命令、软件或任务</p>}
        </div>
        <footer>
          <kbd className="kbd">↑</kbd><kbd className="kbd">↓</kbd>选择
          <kbd className="kbd">Enter</kbd>执行
          <kbd className="kbd">Esc</kbd>关闭
        </footer>
      </motion.div>
    </dialog>
  );
}
