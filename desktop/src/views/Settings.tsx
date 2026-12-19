import { Select } from "@/components/ui/select";
import appIcon from "@/assets/app-icon.svg";
import { PageHeader, usePageActiveRef } from "@/components/PageActivity";
import {
  memo,
  createContext,
  useContext,
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import {
  BellRing,
  Bot,
  Check,
  Copy,
  Database,
  Download,
  ExternalLink,
  FolderOpen,
  FolderPlus,
  Globe,
  Info,
  Search,
  SlidersHorizontal,
  Store as StoreIcon,
  X,
  type LucideIcon,
} from "lucide-react";
import { Hardware } from "@/components/Install";
import { notify, refreshStore, refreshInstalledApps, request, useWorkspaceSelector } from "@/lib/api";
import {
  sameNetwork,
  defaultStoreSettings,
  type StoreSettings,
  showLimit,
  parseLimit,
  type Settings as SettingsModel,
  type TokenStatus,
  type UpdateResult,
} from "@/lib/model";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Modal } from "@/components/ui/dialog";
import { useConfirm, useJob } from "@/components/common";
import { Markdown } from "@/components/Markdown";
import { openRepository } from "@/lib/navigation";
import { RouteCheck } from "./Routes";
import { setZoom, useZoom, ZOOM_LEVELS } from "@/lib/zoom";
import {
  ACCENTS,
  setAccent,
  setThemeMode,
  useAppearance,
  type ThemeMode,
} from "@/lib/appearance";
import notices from "../../THIRD_PARTY_NOTICES.md?raw";

// 改编自 magpie 的 set-tabs、prefs、segs 与设置搜索（MIT，固定来源见第三方声明）。
export const settingsTabs = [
  ["general", "通用", SlidersHorizontal],
  ["installation", "商店与安装", StoreIcon],
  ["downloads", "下载", Download],
  ["network", "网络", Globe],
  ["updates", "关注更新", BellRing],
  ["agent", "Agent 接入", Bot],
  ["data", "数据与备份", Database],
  ["about", "关于", Info],
] as const satisfies readonly (readonly [string, string, LucideIcon])[];
type SettingsTab = (typeof settingsTabs)[number][0];
const SettingsQuery = createContext("");

function Preference({
  title,
  description,
  htmlFor,
  children,
  wide = false,
  keywords = "",
}: {
  title: string;
  description?: string;
  htmlFor?: string;
  children: ReactNode;
  wide?: boolean;
  keywords?: string;
}) {
  const query = useContext(SettingsQuery);
  const words = query.trim().toLocaleLowerCase().split(/\s+/);
  const text = `${title} ${description ?? ""} ${keywords}`.toLocaleLowerCase();
  if (!words.every((word) => text.includes(word))) return null;
  return (
    <div className={`settings-row${wide ? " settings-row-wide" : ""}`}>
      <div className="settings-row-copy">
        {htmlFor ? (
          <label htmlFor={htmlFor}>{title}</label>
        ) : (
          <strong>{title}</strong>
        )}
        {description && <p>{description}</p>}
      </div>
      <div className="settings-row-control">{children}</div>
    </div>
  );
}

function SettingToggle({
  disabled,
  title,
  description,
  checked,
  onChange,
}: {
  title: string;
  description?: string;
  disabled: boolean;
  checked: boolean;
  onChange(value: boolean): void;
}) {
  const id = useId();
  return (
    <Preference title={title} description={description}>
      <fieldset className="settings-segment" data-on={checked}>
        <legend className="sr-only">{title}</legend>
        <span className="settings-segment-thumb" aria-hidden="true" />
        {[false, true].map((value) => (
          <label key={String(value)}>
            <input
              type="radio"
              disabled={disabled}
              name={id}
              checked={checked === value}
              onChange={() => onChange(value)}
            />
            <span>{value ? "开" : "关"}</span>
          </label>
        ))}
      </fieldset>
    </Preference>
  );
}

function SettingsPanel({
  id,
  title,
  hidden,
  children,
}: {
  id: SettingsTab;
  title: string;
  hidden: boolean;
  children: ReactNode;
}) {
  const searching = !!useContext(SettingsQuery).trim();
  return (
    <section
      className="settings-tabpanel"
      id={`settings-panel-${id}`}
      role="tabpanel"
      aria-labelledby={searching ? undefined : `settings-tab-${id}`}
      aria-label={searching ? title : undefined}
      hidden={hidden}
    >
      <h2 className="settings-section-title">{title}</h2>
      {children}
    </section>
  );
}

/** 分类内的一组设置；搜索时整组都没有匹配项会自动隐藏。 */
function SettingsGroup({
  title,
  children,
}: {
  title: string;
  children: ReactNode;
}) {
  return (
    <div className="settings-group">
      <h3>{title}</h3>
      <div className="settings-preferences">{children}</div>
    </div>
  );
}

/** 从资源管理器选择文件夹的列表，不需要手动输入路径。 */
function DirectoryList({
  value,
  onChange,
  disabled,
}: {
  value: string[];
  onChange(value: string[]): void;
  disabled: boolean;
}) {
  const { busy, run, active } = useJob();
  const add = () =>
    run(async () => {
      const path = await request<string | null>("chooseDirectory", {
        initial: value[value.length - 1] ?? null,
      });
      if (!path || !active.current) return;
      if (value.some((item) => item.toLowerCase() === path.toLowerCase())) {
        notify("这个文件夹已经在列表里了");
        return;
      }
      onChange([...value, path]);
    });
  return (
    <div className="directory-list">
      {value.length ? (
        <ul>
          {value.map((path) => (
            <li key={path}>
              <FolderOpen size={14} aria-hidden="true" />
              <span title={path}>{path}</span>
              <Button
                size="icon"
                variant="ghost"
                aria-label={`移除 ${path}`}
                disabled={disabled || busy}
                onClick={() => onChange(value.filter((item) => item !== path))}
              >
                <X size={14} />
              </Button>
            </li>
          ))}
        </ul>
      ) : (
        <p className="muted">还没有添加文件夹。</p>
      )}
      <Button size="sm" disabled={disabled || busy} onClick={add}>
        <FolderPlus size={14} />
        添加文件夹
      </Button>
    </div>
  );
}

/** 自定义镜像列表：输入地址后添加，每项可以移除。 */
function MirrorList({
  value,
  onChange,
  disabled,
}: {
  value: string[];
  onChange(value: string[]): void;
  disabled: boolean;
}) {
  const [text, setText] = useState("");
  const [error, setError] = useState("");
  const add = () => {
    let url: URL;
    try {
      url = new URL(text.trim());
    } catch {
      setError("请输入完整地址，例如 https://example.com/");
      return;
    }
    if (
      url.protocol !== "https:" ||
      url.username ||
      url.password ||
      url.search ||
      url.hash
    ) {
      setError("只支持 https:// 开头、不含账号密码和参数的地址");
      return;
    }
    const normalized = url.href.endsWith("/") ? url.href : `${url.href}/`;
    if (value.includes(normalized)) {
      setError("这个镜像已经在列表里了");
      return;
    }
    if (value.length >= 8) {
      setError("最多添加 8 个镜像");
      return;
    }
    onChange([...value, normalized]);
    setText("");
    setError("");
  };
  return (
    <div className="directory-list">
      {value.length > 0 && (
        <ul>
          {value.map((mirror) => (
            <li key={mirror}>
              <span title={mirror}>{mirror}</span>
              <Button
                size="icon"
                variant="ghost"
                aria-label={`移除 ${mirror}`}
                disabled={disabled}
                onClick={() =>
                  onChange(value.filter((item) => item !== mirror))
                }
              >
                <X size={14} />
              </Button>
            </li>
          ))}
        </ul>
      )}
      <div className="input-row">
        <Input
          aria-label="镜像地址"
          placeholder="https://example.com/"
          value={text}
          disabled={disabled}
          onChange={(event) => {
            setText(event.target.value);
            setError("");
          }}
          onKeyDown={(event) => {
            if (
              event.key === "Enter" &&
              !event.nativeEvent.isComposing &&
              text.trim()
            )
              add();
          }}
        />
        <Button size="sm" disabled={disabled || !text.trim()} onClick={add}>
          添加镜像
        </Button>
      </div>
      {error && <p className="settings-state-note">{error}</p>}
    </div>
  );
}

let networkDirtyFlag = false;
/** 只有网络设置需要手动保存；其余设置改完即保存。 */
export function hasUnsavedSettings() {
  return networkDirtyFlag;
}
export const Settings = memo(function Settings() {
  const visible = usePageActiveRef();
  const { info, settingsSnapshot, connected } = useWorkspaceSelector(
    (workspace) => ({
      info: workspace.info,
      connected: workspace.connected,
      settingsSnapshot: workspace.snapshot?.settings ?? null,
    }),
  );
  const [draft, setDraft] = useState<SettingsModel | null>(settingsSnapshot);
  const [limit, setLimit] = useState(
    showLimit(settingsSnapshot?.limitKib ?? 0),
  );
  const saved = useRef<SettingsModel | null>(settingsSnapshot);
  const queue = useRef<Promise<unknown>>(Promise.resolve());
  const pending = useRef(0);
  const [saveState, setSaveState] = useState<"idle" | "saving" | "saved">(
    "idle",
  );
  const [tokenStatus, setTokenStatus] = useState<TokenStatus | null>(null);
  const [tokenInput, setTokenInput] = useState("");
  const settingsEpoch = useRef(0);
  const [tab, setTab] = useState<SettingsTab>("general");
  const [query, setQuery] = useState("");
  const searching = !!query.trim();
  const [target, setTarget] = useState("");
  const [keep, setKeep] = useState(true);
  const [update, setUpdate] = useState<UpdateResult | null>(null);
  const [about, setAbout] = useState(false);
  const { busy, run, active } = useJob();
  const confirm = useConfirm();
  const zoom = useZoom();
  const appearance = useAppearance();
  // 推送来的设置（例如另一处修改）同步到界面；没保存的网络改动保留。
  useEffect(() => {
    if (!settingsSnapshot || pending.current) return;
    saved.current = settingsSnapshot;
    const editingPattern = document.activeElement?.id === "global-pattern";
    setDraft((old) => {
      if (!old) return settingsSnapshot;
      return {
        ...settingsSnapshot,
        network: networkDirtyFlag ? old.network : settingsSnapshot.network,
        watchAssetPattern: editingPattern ? old.watchAssetPattern : settingsSnapshot.watchAssetPattern,
      };
    });
    if (document.activeElement?.id !== "speed-limit")
      setLimit(showLimit(settingsSnapshot.limitKib));
  }, [settingsSnapshot, saveState]);
  const networkDirty =
    !!draft &&
    !!saved.current &&
    !sameNetwork(draft.network, saved.current.network);
  useEffect(() => {
    networkDirtyFlag = networkDirty;
  }, [networkDirty]);
  /** 按顺序保存，每次都以上一次成功保存的结果为基础；失败时界面恢复原值。 */
  function persist(patch: Partial<SettingsModel>): Promise<boolean> {
    pending.current++;
    setSaveState("saving");
    const work = queue.current.then(async () => {
      const base = saved.current ?? settingsSnapshot!;
      const next = { ...base, ...patch };
      let success = false;
      try {
        await request("saveSettings", { settings: next });
        saved.current = next;
        success = true;
        return true;
      } catch (error) {
        notify(error instanceof Error ? error.message : String(error), "error");
        if (active.current) {
          if (patch.limitKib !== undefined) setLimit(showLimit(base.limitKib));
          setDraft((old) =>
            old
              ? { ...base, network: patch.network ? base.network : old.network }
              : old,
          );
        }
        return false;
      } finally {
        pending.current--;
        if (!pending.current && active.current) {
          setSaveState(success ? "saved" : "idle");
        }
      }
    });
    queue.current = work;
    return work;
  }
  function edit<K extends keyof SettingsModel>(
    key: K,
    value: SettingsModel[K],
  ) {
    setDraft((old) => (old ? { ...old, [key]: value } : old));
  }
  function field<K extends keyof SettingsModel>(
    key: K,
    value: SettingsModel[K],
  ) {
    edit(key, value);
    void persist({ [key]: value } as Partial<SettingsModel>);
  }
  const store = draft?.store ?? defaultStoreSettings;
  const [catalogInput, setCatalogInput] = useState<string | null>(null);
  const storeBusy = busy || !connected || saveState === "saving";
  async function saveStore(patch: Partial<StoreSettings>) {
    const next = { ...store, ...patch };
    edit("store", next);
    if (!await persist({ store: next })) return false;
    if ("installRoot" in patch) await refreshInstalledApps();
    return true;
  }
  function refreshCatalog(url: string) {
    return run(async () => {
      if (url !== store.catalogUrl && !await saveStore({ catalogUrl: url })) return;
      setCatalogInput(null);
      const result = await refreshStore(true);
      if (!result || result.refreshError) notify(result?.refreshError || "刷新失败，请到商店查看详情", "error");
      else notify("商店目录已刷新", "success");
    });
  }
  function saveLimit() {
    const current = saved.current?.limitKib ?? 0;
    if (limit.trim() === showLimit(current)) return;
    try {
      const value = parseLimit(limit, current);
      if (value !== current) field("limitKib", value);
      setLimit(showLimit(value));
    } catch (error) {
      notify(error instanceof Error ? error.message : String(error), "error");
      setLimit(showLimit(current));
    }
  }
  function savePattern() {
    if (draft && draft.watchAssetPattern !== saved.current?.watchAssetPattern)
      void persist({ watchAssetPattern: draft.watchAssetPattern });
  }
  useEffect(() => {
    if (!connected) return;
    let cancelled = false;
    request<TokenStatus>("githubTokenStatus")
      .then((value) => {
        if (!cancelled) setTokenStatus(value);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [connected]);
  const saveNetwork = () =>
    run(async () => {
      if (draft && (await persist({ network: draft.network })) && active.current)
        notify("网络设置已保存并立即生效", "success");
    });
  const saveGithubToken = () =>
    run(async () => {
      const value = tokenInput.trim();
      if (!value) {
        notify("请先粘贴 GitHub Personal Access Token", "error");
        return;
      }
      const res = await request<{ status: TokenStatus }>("setGithubToken", {
        token: value,
      });
      if (!active.current) return;
      setTokenStatus(res.status);
      setTokenInput("");
      notify("GitHub Token 已安全保存到系统凭据库并立即生效", "success");
    });
  const clearGithubToken = () =>
    run(async () => {
      if (!(await confirm("清除 GitHub Token？", "将从系统凭据库移除令牌，后续请求将使用匿名访问。", "清除"))) return;
      const res = await request<{ status: TokenStatus }>("setGithubToken", {
        token: null,
      });
      if (!active.current) return;
      setTokenStatus(res.status);
      setTokenInput("");
      notify("已清除 GitHub Token", "info");
    });
  function selectTab(next: SettingsTab) {
    if (tab !== next || query) settingsEpoch.current++;
    setTab(next);
    setQuery("");
  }
  useEffect(() => {
    const jump = (event: Event) => {
      const target = (event as CustomEvent<SettingsTab | "speed">).detail;
      const next = target === "speed" ? "network" : target;
      selectTab(next);
      requestAnimationFrame(() => {
        if (!visible.current) return;
        const element = document.getElementById(target === "speed" ? "probe-url" : `settings-tab-${next}`);
        element?.scrollIntoView({ block: "center" });
        element?.focus({ preventScroll: true });
      });
    };
    window.addEventListener("githubsp:settings", jump);
    return () => window.removeEventListener("githubsp:settings", jump);
  }, [tab, query]);
  function filterSettings(next: string) {
    if (query !== next) settingsEpoch.current++;
    setQuery(next);
  }
  function tabKeys(event: KeyboardEvent<HTMLDivElement>) {
    const keys = [
      "ArrowLeft",
      "ArrowRight",
      "ArrowUp",
      "ArrowDown",
      "Home",
      "End",
    ];
    if (!keys.includes(event.key)) return;
    event.preventDefault();
    const index = settingsTabs.findIndex(([key]) => key === tab);
    const nextIndex =
      event.key === "Home"
        ? 0
        : event.key === "End"
          ? settingsTabs.length - 1
          : (index +
              (["ArrowRight", "ArrowDown"].includes(event.key) ? 1 : -1) +
              settingsTabs.length) %
            settingsTabs.length;
    const next = settingsTabs[nextIndex][0];
    selectTab(next);
    event.currentTarget
      .querySelector<HTMLButtonElement>(`#settings-tab-${next}`)
      ?.focus();
  }
  return (
    <section className="page settings-page" tabIndex={-1}>
      <PageHeader>
        <h1>设置</h1>
        <div className="header-actions">
          <span className={`autosave-status is-${saveState}`} role="status">
            {saveState === "saving" ? (
              "正在保存…"
            ) : saveState === "saved" ? (
              <>
                <Check size={14} />
                已自动保存
              </>
            ) : (
              "更改会自动保存"
            )}
          </span>
        </div>
      </PageHeader>
      {draft && (
        <div className="settings-layout">
          <aside className="settings-nav">
            <label className="settings-search">
              <Search size={15} aria-hidden="true" />
              <input
                disabled={!connected}
                type="search"
                aria-label="搜索设置"
                placeholder="搜索设置"
                value={query}
                onChange={(e) => filterSettings(e.target.value)}
              />
              {query && (
                <button
                  disabled={!connected}
                  type="button"
                  aria-label="清除设置搜索"
                  onClick={() => filterSettings("")}
                >
                  <X size={14} />
                </button>
              )}
            </label>
            <div
              className="settings-tabs"
              role="tablist"
              aria-label="设置分类"
              aria-orientation="vertical"
              onKeyDown={tabKeys}
            >
              {settingsTabs.map(([key, label, Icon]) => (
                <button
                  disabled={!connected}
                  key={key}
                  type="button"
                  id={`settings-tab-${key}`}
                  role="tab"
                  aria-selected={!searching && tab === key}
                  aria-controls={`settings-panel-${key}`}
                  tabIndex={tab === key ? 0 : -1}
                  onClick={() => selectTab(key)}
                >
                  <Icon size={17} strokeWidth={1.7} aria-hidden="true" />
                  {label}
                  {key === "network" && networkDirty && (
                    <i className="unsaved-dot" title="网络设置有未保存的改动" />
                  )}
                </button>
              ))}
            </div>
          </aside>
          <SettingsQuery.Provider value={query}>
            <div className="settings-panels">
              <SettingsPanel
                id="general"
                title="通用"
                hidden={!searching && tab !== "general"}
              >
                <SettingsGroup title="窗口与通知">
                  <SettingToggle
                    disabled={!connected}
                    checked={draft.closeToTray}
                    onChange={(v) => field("closeToTray", v)}
                    title="关闭窗口后保留在托盘"
                    description="下载和自动检查会在应用运行期间继续。"
                  />
                  <SettingToggle
                    disabled={!connected}
                    checked={draft.backgroundCompletionNotice}
                    onChange={(v) => field("backgroundCompletionNotice", v)}
                    title="后台下载完成提醒"
                    description="窗口未处于前台时，显示下载完成提醒。"
                  />
                  <SettingToggle
                    disabled={!connected}
                    checked={draft.clipboardDetect ?? true}
                    onChange={(v) => field("clipboardDetect", v)}
                    title="识别剪贴板中的 GitHub 链接"
                    description="打开或切回窗口时，若剪贴板里有仓库、版本页或附件链接，在顶部提示下载。只在本机识别，不保存剪贴板内容。"
                  />
                </SettingsGroup>
                <SettingsGroup title="显示">
                  <Preference
                    title="外观"
                    description="浅色、深色，或者跟随 Windows 的设置自动切换。"
                    htmlFor="theme-mode"
                    keywords="主题 深色 暗色 夜间 浅色 外观 跟随系统"
                  >
                    <Select
                      disabled={!connected}
                      id="theme-mode"
                      value={appearance.mode}
                      onValueChange={(next) => setThemeMode(next as ThemeMode)}
                      options={[{ value: "light", label: "浅色" }, { value: "dark", label: "深色" }, { value: "system", label: "跟随系统" }]}
                    />
                  </Preference>
                  <Preference
                    title="主题色"
                    description="按钮、选中项、进度条和链接使用的颜色。立即生效，只对这台电脑有效。"
                    keywords="颜色 配色 主题色 强调色 蓝色 青绿 紫色 石墨"
                  >
                    <div className="accent-swatches" role="radiogroup" aria-label="主题色">
                      {ACCENTS.map(([key, label]) => (
                        <button
                          disabled={!connected}
                          key={key}
                          type="button"
                          role="radio"
                          aria-checked={appearance.accent === key}
                          className="accent-swatch"
                          data-swatch={key}
                          onClick={() => setAccent(key)}
                        >
                          <i aria-hidden="true" />
                          {label}
                        </button>
                      ))}
                    </div>
                  </Preference>
                  <Preference
                    title="界面缩放"
                    description="整个界面等比放大或缩小，字太小时可以调大。立即生效，只对这台电脑有效。"
                    htmlFor="ui-zoom"
                    keywords="字体 字号 大小 缩放 放大 看不清"
                  >
                    <Select
                      disabled={!connected}
                      id="ui-zoom"
                      value={String(zoom)}
                      onValueChange={(next) => setZoom(Number(next))}
                      options={ZOOM_LEVELS.map((level) => ({ value: String(level), label: level + "%" + (level === 100 ? "（默认）" : "") }))}
                    />
                  </Preference>
                  <SettingToggle
                    disabled={!connected}
                    checked={draft.reduceMotion}
                    onChange={(v) => field("reduceMotion", v)}
                    title="减少界面动效"
                    description="关闭页面切换和导航动画。系统关闭了动画时也会自动生效。"
                  />
                </SettingsGroup>
              </SettingsPanel>
              <SettingsPanel id="installation" title="商店与安装" hidden={!searching && tab !== "installation"}>
                <SettingsGroup title="启动与安装">
                  <Preference title="启动默认页面" htmlFor="start-view" wide keywords="商店 下载队列 首页 自动">
                    <Select id="start-view" disabled={storeBusy} value={store.defaultStartView}
                      options={[{ value: "", label: "自动（新用户进商店 / 老用户进队列）" },
                        { value: "store", label: "发现商店" }, { value: "queue", label: "下载队列" }]}
                      onValueChange={value => saveStore({ defaultStartView: value as StoreSettings["defaultStartView"] })} />
                  </Preference>
                  <Preference title="便携软件安装目录" wide keywords="商店 路径 文件夹"
                    description="更改目录不会移动已安装的软件。切回原目录即可继续管理。">
                    <div className="store-copy">
                      <span>{store.installRoot ?? info?.defaultInstallRoot}</span>
                      <div className="store-actions">
                        <Button disabled={storeBusy} onClick={() => run(async () => {
                          const installRoot = await request<string | null>("pickInstallDirectory");
                          if (installRoot) await saveStore({ installRoot });
                        })}>选择目录</Button>
                        <Button disabled={storeBusy || !store.installRoot} onClick={() => saveStore({ installRoot: null })}>恢复默认</Button>
                      </div>
                    </div>
                  </Preference>
                  <SettingToggle disabled={storeBusy} title="默认创建桌面快捷方式" description="安装便携软件时生效。"
                    checked={store.createDesktopShortcut} onChange={value => saveStore({ createDesktopShortcut: value })} />
                  <SettingToggle disabled={storeBusy} title="默认创建开始菜单快捷方式" description="安装便携软件时生效。"
                    checked={store.createStartMenuShortcut} onChange={value => saveStore({ createStartMenuShortcut: value })} />
                </SettingsGroup>
                <SettingsGroup title="目录与设备">
                  <Preference title="商店目录源地址" htmlFor="catalog-url" wide keywords="刷新 恢复默认源 catalogUrl"
                    description="仅使用可信的 HTTPS 目录。点击「立即刷新目录」保存地址并联网刷新。">
                    <div className="store-copy">
                      <Input id="catalog-url" disabled={storeBusy} spellCheck={false}
                        value={catalogInput ?? store.catalogUrl} onChange={e => setCatalogInput(e.target.value)}
                        onKeyDown={e => { if (e.key === "Enter") refreshCatalog(e.currentTarget.value.trim()); }} />
                      <div className="store-actions">
                        <Button disabled={storeBusy} onClick={() => refreshCatalog((catalogInput ?? store.catalogUrl).trim())}>立即刷新目录</Button>
                        <Button disabled={storeBusy} onClick={() => refreshCatalog(defaultStoreSettings.catalogUrl)}>恢复默认源</Button>
                      </div>
                    </div>
                  </Preference>
                  <Preference title="本机硬件检测" wide keywords="系统架构 物理内存 显卡 显存 GPU">
                    {info?.hardware ? <Hardware hardware={info.hardware} /> : "暂未获取硬件信息"}
                  </Preference>
                </SettingsGroup>
              </SettingsPanel>
              <SettingsPanel
                id="downloads"
                title="下载"
                hidden={!searching && tab !== "downloads"}
              >
                <SettingsGroup title="速度">
                  <Preference
                    title="下载速度上限"
                    description="填 0 表示不限速。离开输入框或按回车后保存。"
                    htmlFor="speed-limit"
                    keywords="限速 MB/s"
                  >
                    <Input
                      disabled={!connected}
                      id="speed-limit"
                      inputMode="decimal"
                      value={limit}
                      onChange={(e) => setLimit(e.target.value)}
                      onBlur={saveLimit}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") saveLimit();
                      }}
                      aria-describedby="speed-unit"
                    />
                    <span id="speed-unit" className="muted">
                      MB/s
                    </span>
                  </Preference>
                  <Preference
                    title="同时连接数"
                    description="大于 2 MB 的文件会分成几段同时下载，通常能明显提速。连接太多可能被下载服务临时限制。对之后开始的下载生效。"
                    htmlFor="connections"
                    keywords="分段 多线程 加速 连接"
                  >
                    <Select
                      id="connections"
                      value={String(draft.connections ?? 4)}
                      disabled={busy || !connected}
                      onValueChange={(next) =>
                        field("connections", Number(next))
                      }
                      options={[1, 2, 3, 4, 5, 6, 7, 8].map((count) => ({ value: String(count), label: count === 1 ? "1（不分段）" : count === 4 ? "4（推荐）" : String(count) }))}
                    />
                  </Preference>
                  <Preference
                    title="同时下载任务数"
                    description="同时进行的下载任务上限（1–3），共享全局限速。"
                    htmlFor="max-concurrent-downloads"
                    keywords="并发 同时下载 队列 任务数"
                  >
                    <Select
                      id="max-concurrent-downloads"
                      value={String(draft.maxConcurrentDownloads ?? 1)}
                      disabled={busy || !connected}
                      onValueChange={(next) =>
                        field("maxConcurrentDownloads", Number(next))
                      }
                      options={[1, 2, 3].map((count) => ({ value: String(count), label: count === 1 ? "1（串行，默认）" : count + " 个任务" }))}
                    />
                  </Preference>
                </SettingsGroup>
                <SettingsGroup title="附件选择">
                  <SettingToggle
                    disabled={!connected}
                    checked={draft.autoMatchPlatform}
                    onChange={(v) => field("autoMatchPlatform", v)}
                    title="自动勾选匹配的附件"
                    description="只有一个附件符合平台、架构和安装版偏好时自动勾选，否则由你选择。"
                  />
                </SettingsGroup>
              </SettingsPanel>
              <SettingsPanel
                id="network"
                title="网络"
                hidden={!searching && tab !== "network"}
              >
                <SettingsGroup title="代理与镜像">
                  <Preference
                    title="网络代理"
                    description="读取版本和下载附件都会使用。支持 HTTP / HTTPS / SOCKS5，保存后立即生效，无需重启。"
                    htmlFor="proxy-mode"
                    keywords="网络 代理 直连 系统 HTTP HTTPS SOCKS5"
                  >
                    <Select
                      id="proxy-mode"
                      value={draft.network?.proxyMode ?? "direct"}
                      disabled={busy || !connected}
                      onValueChange={(next) =>
                        edit("network", {
                          proxyUrl: "",
                          mirrors: [],
                          ...draft.network,
                          proxyMode: next as
                            "direct" | "system" | "custom",
                        })
                      }
                      options={[{ value: "direct", label: "不使用代理" }, { value: "system", label: "跟随系统代理" }, { value: "custom", label: "自定义 HTTP / HTTPS / SOCKS5 代理" }]}
                    />
                  </Preference>
                  {draft.network?.proxyMode === "custom" && (
                    <Preference
                      title="代理地址"
                      description="例如 http://127.0.0.1:7890 或 socks5://127.0.0.1:1080，不支持带账号密码的代理。"
                      htmlFor="proxy-url"
                      keywords="HTTP HTTPS SOCKS5 网络"
                    >
                      <Input
                        id="proxy-url"
                        disabled={busy || !connected}
                        value={draft.network.proxyUrl}
                        onChange={(event) =>
                          edit("network", {
                            mirrors: [],
                            ...draft.network,
                            proxyMode: "custom",
                            proxyUrl: event.target.value.trim(),
                          })
                        }
                      />
                    </Preference>
                  )}
                  <Preference
                    title="自定义镜像"
                    description="添加你常用的 GitHub 加速地址，下载时会和内置线路一起测速、自动选最快的。镜像服务能看到你下载的附件地址。保存后立即生效。"
                    keywords="镜像 加速 线路 mirror 代理"
                    wide
                  >
                    <MirrorList
                      value={draft.network?.mirrors ?? []}
                      disabled={busy || !connected}
                      onChange={(mirrors) =>
                        edit("network", {
                          proxyMode: "direct",
                          proxyUrl: "",
                          ...draft.network,
                          mirrors,
                        })
                      }
                    />
                  </Preference>
                  {networkDirty && !searching && (
                    <div className="settings-row settings-apply" role="status">
                      <span>网络设置有改动，点击保存立即生效。</span>
                      <Button
                        variant="ghost"
                        disabled={busy || !connected}
                        onClick={() =>
                          edit("network", saved.current?.network)
                        }
                      >
                        放弃
                      </Button>
                      <Button
                        variant="default"
                        disabled={busy || !connected}
                        onClick={saveNetwork}
                      >
                        保存
                      </Button>
                    </div>
                  )}
                </SettingsGroup>
                <SettingsGroup title="GitHub API 认证">
                  <Preference
                    title="Personal Access Token（可选）"
                    description={
                      tokenStatus?.configured
                        ? `已保存至 Windows 凭据管理器（${tokenStatus.hint ?? "已配置"}），API 限额提升至 5000 次/小时；Token 仅发送给 api.github.com，不会写入数据库、日志或镜像请求。`
                        : "未认证的 GitHub API 限额为 60 次/小时。配置只读 PAT 可提升至 5000 次/小时，保存在 Windows 凭据管理器中，仅发往 api.github.com。"
                    }
                    htmlFor="github-pat-input"
                    keywords="Token PAT GitHub API 限流 认证 凭据"
                    wide
                  >
                    <div className="input-row">
                      <Input
                        id="github-pat-input"
                        onKeyDown={(event) => {
                          if (event.key === "Enter" && !event.nativeEvent.isComposing && tokenInput.trim())
                            void saveGithubToken();
                        }}
                        type="password"
                        autoComplete="off"
                        disabled={busy || !connected}
                        placeholder={
                          tokenStatus?.configured
                            ? "输入新 Token 以替换当前凭据"
                            : "粘贴 ghp_ 或 github_pat_ 开头的 Token"
                        }
                        value={tokenInput}
                        onChange={(e) => setTokenInput(e.target.value)}
                      />
                      <Button
                        size="sm"
                        variant="default"
                        disabled={busy || !connected || !tokenInput.trim()}
                        onClick={saveGithubToken}
                      >
                        保存 Token
                      </Button>
                      {tokenStatus?.configured && (
                        <Button
                          size="sm"
                          variant="ghost"
                          disabled={busy || !connected}
                          onClick={clearGithubToken}
                        >
                          清除
                        </Button>
                      )}
                    </div>
                  </Preference>
                </SettingsGroup>
                <SettingsGroup title="线路检测">
                  <Preference
                    title="线路检测"
                    description="下载一小段附件（约 0.5 MB，最多 10 秒），比较 GitHub 直连和加速线路的速度。使用加速线路时，加速服务能看到你下载的附件地址。"
                    keywords="线路 测速 加速 直连 GH-Proxy ghproxy 诊断"
                    wide
                  >
                    <RouteCheck />
                  </Preference>
                </SettingsGroup>
              </SettingsPanel>
              <SettingsPanel
                id="updates"
                title="关注更新"
                hidden={!searching && tab !== "updates"}
              >
                <SettingsGroup title="检查">
                  <SettingToggle
                    disabled={!connected}
                    checked={draft.autoCheck}
                    onChange={(v) => field("autoCheck", v)}
                    title="自动检查新版本"
                    description="GitHubSP 运行期间按下面的间隔检查。"
                  />
                  <Preference title="检查间隔" htmlFor="check-interval">
                    <Select
                      disabled={!connected}
                      id="check-interval"
                      value={String(draft.watchIntervalMs)}
                      onValueChange={(next) =>
                        field("watchIntervalMs", Number(next))
                      }
                      options={[{ value: "900000", label: "15 分钟" }, { value: "3600000", label: "1 小时" }, { value: "21600000", label: "6 小时" }, { value: "86400000", label: "24 小时" }]}
                    />
                  </Preference>
                  <SettingToggle
                    disabled={!connected}
                    checked={draft.watchNotifications}
                    onChange={(v) => field("watchNotifications", v)}
                    title="发现新版本时提醒"
                  />
                </SettingsGroup>
                <SettingsGroup title="新版本">
                  <SettingToggle
                    disabled={!connected}
                    checked={draft.watchIncludePrerelease}
                    onChange={(v) => field("watchIncludePrerelease", v)}
                    title="包含预发布版本"
                  />
                  <SettingToggle
                    disabled={!connected}
                    checked={draft.watchAutoDownload}
                    onChange={(v) => field("watchAutoDownload", v)}
                    title="自动下载新版本"
                    description="符合规则的附件会自动加入下载队列。"
                  />
                  <Preference title="自动下载附件" htmlFor="asset-mode">
                    <Select
                      disabled={!connected}
                      id="asset-mode"
                      value={String(draft.watchAssetMode)}
                      onValueChange={(next) =>
                        field("watchAssetMode", Number(next))
                      }
                      options={[{ value: "0", label: "优先安装包" }, { value: "1", label: "全部附件" }, { value: "2", label: "不下载附件" }]}
                    />
                  </Preference>
                  <Preference
                    title="附件名匹配规则"
                    description="每个项目也可以在「我的软件 → 项目设置」里单独设定。"
                    htmlFor="global-pattern"
                  >
                    <Input
                      disabled={!connected}
                      id="global-pattern"
                      placeholder="*windows*x64*.zip"
                      value={draft.watchAssetPattern}
                      onChange={(e) =>
                        edit("watchAssetPattern", e.target.value)
                      }
                      onBlur={savePattern}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") savePattern();
                      }}
                    />
                  </Preference>
                </SettingsGroup>
              </SettingsPanel>
              <SettingsPanel
                id="agent"
                title="Agent 接入"
                hidden={!searching && tab !== "agent"}
              >
                <SettingsGroup title="权限">
                  <SettingToggle
                    disabled={!connected}
                    title="允许本机 Agent 使用 GitHubSP"
                    description="让本机的 AI 助手通过插件查询版本、添加下载。开启后需重启应用，关闭立即生效。"
                    checked={draft.agent?.enabled ?? false}
                    onChange={(enabled) =>
                      field("agent", {
                        enabled,
                        allowedDirectories:
                          draft.agent?.allowedDirectories ?? [],
                      })
                    }
                  />
                  <Preference
                    title="允许的下载目录"
                    description="AI 助手只能把文件下载到这些文件夹及其子文件夹，它不能运行下载的文件。"
                    keywords="目录 文件夹 Agent"
                    wide
                  >
                    <DirectoryList
                      value={(draft.agent?.allowedDirectories ?? []).filter(
                        (value) => value.trim(),
                      )}
                      disabled={busy || !connected}
                      onChange={(allowedDirectories) =>
                        field("agent", {
                          enabled: draft.agent?.enabled ?? false,
                          allowedDirectories,
                        })
                      }
                    />
                  </Preference>
                </SettingsGroup>
              </SettingsPanel>
              <SettingsPanel
                id="data"
                title="数据与备份"
                hidden={!searching && tab !== "data"}
              >
                <SettingsGroup title="数据">
                  <Preference
                    title="当前数据目录"
                    description={info?.directory}
                    keywords="存储 路径 打开目录"
                  >
                    <Button
                      size="sm"
                      disabled={busy || !connected}
                      onClick={() =>
                        run(() => request("openDirectory", { taskId: null }))
                      }
                    >
                      <FolderOpen size={14} />
                      打开目录
                    </Button>
                  </Preference>
                  <Preference
                    title="导出备份"
                    description="把关注、下载记录和设置导出成一个备份文件。"
                    keywords="导出 SQLite 备份"
                  >
                    <Button
                      size="sm"
                      disabled={busy || !connected}
                      onClick={() =>
                        run(async () => {
                          const path = await request<string | null>(
                            "exportBackup",
                          );
                          if (path)
                            notify(
                              `备份已导出并通过完整性检查：${path}`,
                              "success",
                            );
                        })
                      }
                    >
                      导出备份
                    </Button>
                  </Preference>
                  <Preference
                    title="迁移数据目录"
                    keywords="将原目录作为备份保留 新目录 迁移并重启"
                    htmlFor="migration-directory"
                    description={
                      networkDirty
                        ? "请先保存或放弃网络设置的改动。"
                        : "把应用数据搬到新文件夹，下载好的文件留在原处。"
                    }
                    wide
                  >
                    <div className="input-row">
                      <Input
                        id="migration-directory"
                        value={target}
                        disabled={!connected || !info?.migrationAllowed || busy}
                        onChange={(e) => setTarget(e.target.value)}
                        placeholder="选择一个新的空文件夹"
                      />
                      <Button
                        disabled={!connected || !info?.migrationAllowed || busy}
                        aria-label="浏览迁移目标"
                        onClick={() =>
                          run(async () => {
                            const path = await request<string | null>(
                              "chooseDirectory",
                              { initial: target || null },
                            );
                            if (path && active.current) setTarget(path);
                          })
                        }
                      >
                        <FolderOpen size={15} />
                      </Button>
                    </div>
                    <div className="settings-migration-actions">
                      <label className="checkbox-line">
                        <input
                          type="checkbox"
                          checked={keep}
                          onChange={(e) => setKeep(e.target.checked)}
                          disabled={!connected || busy || !info?.migrationAllowed}
                        />
                        将原目录作为备份保留
                      </label>
                      <Button
                        disabled={
                          !connected || !info?.migrationAllowed ||
                          busy ||
                          !target.trim() ||
                          networkDirty
                        }
                        onClick={() =>
                          run(async () => {
                            const revision = settingsEpoch.current;
                            const inspected = await request<{
                              directory: string;
                              state: string;
                            }>("inspectMigration", {
                              directory: target.trim(),
                            });
                            if (
                              !active.current ||
                              !visible.current ||
                              revision !== settingsEpoch.current
                            )
                              return;
                            if (inspected.state === "missing") {
                              if (
                                !(await confirm(
                                  "创建迁移目标目录？",
                                  inspected.directory,
                                  "创建目录",
                                )) ||
                                !active.current ||
                                !visible.current ||
                                revision !== settingsEpoch.current
                              )
                                return;
                              await request("createDirectory", {
                                directory: inspected.directory,
                              });
                            }
                            if (
                              !active.current ||
                              !visible.current ||
                              revision !== settingsEpoch.current ||
                              !(await confirm(
                                "迁移数据并重启？",
                                `下载将保存并暂停。目标目录：${inspected.directory}\n${keep ? "原目录保留为备份。" : "迁移成功后清理原目录中已校验的应用数据。"}下载文件和续传分片保留在原位置。`,
                                "迁移并重启",
                              ))
                            )
                              return;
                            await request("migrate", {
                              directory: inspected.directory,
                              keepBackup: keep,
                            });
                          })
                        }
                      >
                        迁移并重启
                      </Button>
                    </div>
                    {!info?.migrationAllowed && (
                      <p className="settings-state-note">
                        当前是测试或随身数据模式，不能迁移数据目录。
                      </p>
                    )}
                    {info?.locationState?.message && (
                      <p className="settings-state-note">
                        {info.locationState.message}
                      </p>
                    )}
                  </Preference>
                </SettingsGroup>
              </SettingsPanel>
              <SettingsPanel
                id="about"
                title="关于"
                hidden={!searching && tab !== "about"}
              >
                <SettingsGroup title="应用">
                  <Preference
                    title="GitHubSP"
                    description={`版本 ${info?.version ?? "0.6.0"}`}
                    keywords="检查应用更新 版本"
                  >
                    <img
                      className="settings-app-icon"
                      src={appIcon}
                      width="32"
                      height="32"
                      alt=""
                    />
                    <Button
                      size="sm"
                      disabled={busy || !connected}
                      onClick={() =>
                        run(async () => {
                          const revision = settingsEpoch.current;
                          const result =
                            await request<UpdateResult>("checkUpdate");
                          if (
                            active.current &&
                            visible.current &&
                            revision === settingsEpoch.current
                          )
                            setUpdate(result);
                        })
                      }
                    >
                      检查应用更新
                    </Button>
                  </Preference>
                  <SettingToggle
                    disabled={!connected}
                    checked={draft.logEnabled}
                    onChange={(v) => field("logEnabled", v)}
                    title="记录本地诊断日志"
                    description="仅保存在本地，不记录令牌和剪贴板内容。"
                  />
                  <Preference
                    title="诊断信息"
                    description="复制诊断信息以便排查应用问题。"
                  >
                    <Button
                      size="sm"
                      disabled={busy || !connected}
                      onClick={() =>
                        run(async () => {
                          const text = await request<string>("diagnostics");
                          await request("copy", { text });
                          notify("诊断信息已复制", "success");
                        })
                      }
                    >
                      <Copy size={14} />
                      复制诊断信息
                    </Button>
                  </Preference>
                  <Preference
                    title="开源许可"
                    description="查看本应用使用的开源项目和许可。"
                    keywords="MIT 协议 版权 关于与许可"
                  >
                    <Button size="sm" disabled={!connected} onClick={() => setAbout(true)}>
                      关于与许可
                      <ExternalLink size={13} />
                    </Button>
                  </Preference>
                </SettingsGroup>
              </SettingsPanel>
              <p className="settings-empty" role="status">
                没有找到匹配的设置，试试“代理”“备份”或“更新”。
              </p>
            </div>
          </SettingsQuery.Provider>
        </div>
      )}
      <Modal
        open={!!update}
        onClose={() => setUpdate(null)}
        wide
        title="应用更新"
        description={update?.message}
        footer={
          <>
            <Button onClick={() => setUpdate(null)}>关闭</Button>
            {update?.latestRelease && (
              <Button
                disabled={!connected}
                variant="default"
                onClick={() => {
                  setUpdate(null);
                  openRepository(update.latestRelease!.url);
                }}
              >
                查看版本与下载附件
                <ExternalLink size={14} />
              </Button>
            )}
          </>
        }
      >
        <p>
          当前版本：{update?.current}　最新版本：{update?.latest || "尚未取得"}
        </p>
        {update?.notes && <Markdown>{update.notes}</Markdown>}
      </Modal>
      <Modal
        open={about}
        onClose={() => setAbout(false)}
        title="关于 GitHubSP"
        description="公开 GitHub Release 附件下载工作台"
        footer={<Button onClick={() => setAbout(false)}>关闭</Button>}
      >
        <p>下载 GitHub Release 附件，管理下载记录与项目更新。</p>
        <p className="form-note">
          界面适配了 magpie 的页面与导航，以及 cc-switch 的基础控件和 Motrix
          的任务进度组件，保留相关版权与 MIT
          许可。完整来源与依赖声明随安装版和免安装版提供。
        </p>
        <details>
          <summary>完整第三方声明</summary>
          <pre className="license-text">{notices}</pre>
        </details>
        <Button
          disabled={!connected}
          variant="ghost"
          onClick={() =>
            run(() =>
              request("openLink", {
                url: "https://github.com/lkuliuying/githubsp",
              }),
            )
          }
        >
          项目主页
          <ExternalLink size={13} />
        </Button>
      </Modal>
    </section>
  );
});
