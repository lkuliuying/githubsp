import { memo, useEffect, useRef, useState } from "react";
import { ArrowRight, BellPlus, ExternalLink, Link, RefreshCw, Search, Sparkles } from "lucide-react";
import { Busy, Empty, useJob } from "@/components/common";
import { Hardware, InstallButton, inProgress, JobButton, useInstalledActions } from "@/components/Install";
import { Menu } from "@/components/Menu";
import { PageHeader, usePageActive } from "@/components/PageActivity";
import { RailCard, useWideLayout } from "@/components/PageRail";
import { SoftwareAvatar } from "@/components/SoftwareAvatar";
import { Button } from "@/components/ui/button";
import { Modal } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { navigate, notify, refreshStore, request, useWorkspaceSelector } from "@/lib/api";
import type { StoreApp } from "@/lib/model";
import { clearStoreTarget, openRepository, pendingStoreApp } from "@/lib/navigation";
import { useSpringThumb } from "@/lib/useSpringThumb";

const filters = ["全部", "精选推荐", "便携免安装", "已安装"];

function portable(app: StoreApp) {
  const { preferredMode, assetPatterns } = app.installStrategy;
  return preferredMode !== "installer" || assetPatterns.portableX64 || assetPatterns.portableArm64;
}

export const Store = memo(function Store() {
  const { data, installed, jobs, error, favorites, connected } = useWorkspaceSelector(s => ({
    data: s.storeData, installed: s.installedApps, jobs: s.installJobs,
    error: s.storeError, favorites: s.snapshot?.favorites, connected: s.connected,
  }));
  const page = useRef<HTMLElement>(null);
  const wide = useWideLayout(page);
  const visible = usePageActive();
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState("");
  const [filter, setFilter] = useState(filters[0]);
  const categories = useSpringThumb(category);
  const shortcuts = useSpringThumb(filter);
  const [selection, select] = useState("");
  const [bundle, setBundle] = useState("");
  const { busy, run } = useJob();
  const actions = useInstalledActions();
  const refresh = () => run(() => refreshStore(true));
  const apps = data?.index.apps ?? [];
  const collection = data?.index.collections.find(c => c.id === bundle);
  const members = collection?.appIds.flatMap(id => apps.filter(app => app.id === id)) ?? [];
  const close = () => { setBundle(""); select(""); };
  const manual = (app: StoreApp, latestOnly: boolean) => {
    close();
    openRepository(app.repository, true, latestOnly);
  };
  const github = (app: StoreApp) => run(() => request("openLink", { url: `https://github.com/${app.repository}` }));

  useEffect(() => {
    if (!visible || !data) return;
    const locate = () => {
      if (!pendingStoreApp) return;
      const match = data.index.apps.find(app => app.id === pendingStoreApp || app.repository.toLowerCase() === pendingStoreApp);
      clearStoreTarget();
      if (!match) return notify("当前商店目录未收录该软件。");
      setQuery("");
      setCategory("");
      setFilter(filters[0]);
      select(match.id);
      if (wide) requestAnimationFrame(() => {
        page.current?.querySelector<HTMLButtonElement>(`[data-app="${match.id}"]`)?.focus();
      });
    };
    locate();
    window.addEventListener("githubsp:store", locate);
    return () => window.removeEventListener("githubsp:store", locate);
  }, [visible, data, wide]);

  const installedFor = (app: StoreApp) => installed.find(item =>
    item.appId === app.id && item.repository.toLowerCase() === app.repository.toLowerCase());
  const words = query.trim().toLowerCase().split(/\s+/);
  const shown = apps.filter(app => {
    if (category && app.category !== category) return false;
    if (filter === "精选推荐" && !app.featured) return false;
    if (filter === "便携免安装" && !portable(app)) return false;
    if (filter === "已安装") {
      const record = installedFor(app);
      if (!record?.executableExists || record.mode === "installer_launched") return false;
    }
    const text = [app.name, app.tagline, app.summary, app.repository, ...app.tags].join(" ").toLowerCase();
    return words.every(word => text.includes(word));
  });
  const selected = shown.find(app => app.id === selection) ?? (wide ? shown[0] : undefined);
  const follow = () => run(async () => {
    const fresh = members.filter(app => !favorites?.some(f => f.repository.toLowerCase() === app.repository.toLowerCase()));
    const failed: string[] = [];
    for (const app of fresh) {
      try {
        await request("favoriteAdd", { input: `https://github.com/${app.repository}` });
      } catch {
        failed.push(app.name);
      }
    }
    const message = fresh.length ? `已新增关注 ${fresh.length - failed.length} 款软件` : "已经关注全部软件";
    notify(failed.length ? `${message}，关注失败：${failed.join("、")}` : message, failed.length ? "error" : "success");
  });

  function controls(app: StoreApp, detail = false, member = false) {
    const record = installedFor(app);
    const managed = record && record.mode !== "installer_launched" ? record : undefined;
    const job = jobs.find(j => j.appId === app.id && j.repository.toLowerCase() === app.repository.toLowerCase() && inProgress(j));
    const status = job ? job.stage === "ready_to_launch" ? "待启动安装" : job.stage === "installing" && job.mode === "portable_zip" ? "解压中" : ""
      : managed ? managed.executableExists ? "已安装" : "主程序缺失" : record ? "已启动安装向导" : "";
    return <>
      <div className="store-actions">
        {status && <small className="store-state">{status}</small>}
        {member && !job && !status && <small className="muted">未安装</small>}
        {job ? <JobButton job={job} /> : managed?.executableExists ?
          <Button variant="default" size="sm" disabled={actions.busy} onClick={() => actions.open(app.id)}>打开</Button>
          : <InstallButton app={app} onManual={close} />}
        {!member && <Button size="sm" onClick={() => manual(app, true)}>仅下载</Button>}
        {!detail && !member && <Menu label={`${app.name} 的更多操作`} items={[
          { label: "全部版本", onSelect: () => manual(app, false) },
          { label: "打开 GitHub", onSelect: () => github(app) },
          managed?.installDirExists && { label: "打开安装目录", onSelect: () => actions.folder(app.id) },
        ]} />}
      </div>
      {detail && <div className="store-actions">
        <Button size="sm" onClick={() => manual(app, false)}>全部版本与附件</Button>
        <Button size="sm" onClick={() => github(app)}>打开 GitHub <ExternalLink size={13} /></Button>
        {managed && <>
          <Button size="sm" disabled={actions.busy || !managed.installDirExists} onClick={() => actions.folder(app.id)}>打开安装目录</Button>
          <Button size="sm" variant="ghost" disabled={actions.busy || !!job} onClick={() => actions.uninstall(managed)}>卸载软件</Button>
        </>}
      </div>}
    </>;
  }

  const detail = selected && data && <div className="store-copy">
    <div className="store-line"><SoftwareAvatar repository={selected.repository} />{selected.repository}</div>
    <p>{selected.summary}</p>
    {controls(selected, true)}
    <strong>{selected.latestSnapshot.tag} · 中文更新要点</strong>
    <p>{selected.latestSnapshot.summaryZh}</p>
    <Hardware hardware={data.hardware} />
    <p>{selected.gpuHint === "recommended_vram_8g" ? "运行较大本地模型建议至少 8 GB 显存，请核对模型要求。" :
      selected.gpuHint === "optional_gpu" ? "可选显卡加速，请核对驱动和模型兼容性。" : "无额外显卡提示，具体要求以项目说明为准。"}</p>
    <div className="store-note">安装前会重新读取 GitHub 发布附件。若 Windows SmartScreen 提示未知发布者，请核对来源、签名与校验结果；无法确认时请取消运行。</div>
  </div>;

  return <section ref={page} tabIndex={-1} className={`page store-page ${wide ? "has-rail" : ""}`}>
    <PageHeader>
      <div className="store-title"><h1>发现商店</h1><small>开源软件商店</small></div>
      <div className="header-actions">
        {data && <div className="header-stats">
          <span><strong>{apps.length}</strong> 款软件</span>
          <span>AI 专区 <strong>{apps.filter(app => app.category === "ai").length}</strong></span>
          <span className="store-gpu">{data.hardware.arch} · {data.hardware.gpus[0]?.name ?? "显卡未知"}</span>
        </div>}
        <Button disabled={busy || !connected} aria-label="刷新目录" tooltip="刷新目录" onClick={refresh}><RefreshCw size={14} className={busy ? "spin" : ""} /><span className="collapsible-label">刷新目录</span></Button>
        <Button aria-label="手动输入链接" tooltip="手动输入链接" onClick={() => navigate("new")}><Link size={14} /><span className="collapsible-label">手动输入链接</span></Button>
      </div>
    </PageHeader>
    <div className="page-split">
      <div className="page-main">
        {(error || data?.refreshError) && <div className="store-banner" role="status">
          <span>目录刷新失败{data && `，正在使用${data.source === "bundled" ? "内置" : "缓存"}目录`}。{error || data?.refreshError}</span>
          <Button size="sm" disabled={busy} onClick={refresh}>重试</Button>
        </div>}
        {!data && !error && (connected ? <Busy text="正在读取商店目录…" /> : <p>请连接桌面版以浏览商店。</p>)}
        {data && <>
          <div className="store-tools">
            <label className="search-box"><Search size={15} />
              <Input type="search" aria-label="搜索商店软件" placeholder="搜索软件、用途或仓库…" value={query}
                onChange={e => { setQuery(e.target.value); select(""); }} />
            </label>
            <div className="tabs" role="group" aria-label="快捷筛选" ref={shortcuts.root}>
              <span className="tab-thumb" ref={shortcuts.thumb} aria-hidden="true" />
              {filters.map(key => <button key={key} className={filter === key ? "selected" : ""} aria-pressed={filter === key}
                onClick={() => { setFilter(key); select(""); }}>{key}</button>)}
            </div>
          </div>
          <div className="tabs store-categories" ref={categories.root} role="group" aria-label="软件分类">
            <span className="tab-thumb" ref={categories.thumb} aria-hidden="true" />
            {[{ id: "", name: "全部", highlight: false }, ...data.index.categories].map(item =>
              <button key={item.id} className={category === item.id ? "selected" : ""} data-highlight={item.highlight || undefined}
                aria-pressed={category === item.id} onClick={() => { setCategory(item.id); select(""); }}>
                {item.highlight && <Sparkles size={14} />}{item.name}
              </button>)}
          </div>
          <div className="store-results" key={category + filter + query}>
            {!category && !query.trim() && <>
              <h2>装机合集</h2>
              <div className="store-bundles">{data.index.collections.slice(0, 4).map(c =>
                <button key={c.id} onClick={() => setBundle(c.id)}>
                  <small>{c.badge} · {c.appIds.length} 款 <ArrowRight size={13} /></small>
                  <strong>{c.title}</strong>
                </button>)}</div>
            </>}
            <h2>{category ? data.index.categories.find(c => c.id === category)?.name : "软件列表"} <small>{shown.length} 款</small></h2>
            <div className="store-grid">{shown.map(app =>
              <article className="store-card" data-selected={selected?.id === app.id || undefined} key={app.id}>
                <button className="store-card-main" data-app={app.id} aria-label={`查看 ${app.name} 的详情`} aria-expanded={selected?.id === app.id} onClick={() => select(app.id)}>
                  <span className="store-line"><SoftwareAvatar repository={app.repository} /><strong>{app.name}</strong></span>
                  <span>{app.tagline}</span>
                  <span className="store-badges">{app.beginnerBadges.slice(0, 3).map(b => <small key={b}>{b}</small>)}</span>
                </button>
                {controls(app)}
              </article>)}</div>
            {!shown.length && <Empty title="没有匹配的软件" description="换个关键词或调整分类和筛选条件。" />}
          </div>
        </>}
      </div>
      {wide && <aside className="page-rail" aria-label="商店详情" key={selected?.id}>
        {selected ? <RailCard title={selected.name}>{detail}</RailCard> :
          <RailCard title="本机环境">{data && <Hardware hardware={data.hardware} />}
            <p className="rail-note">选择软件可查看中文介绍、更新要点和硬件建议。</p>
          </RailCard>}
      </aside>}
    </div>
    <Modal open={!wide && !!selected} title={selected?.name ?? "软件详情"} onClose={close}>{detail}</Modal>
    <Modal open={!!collection} wide title={collection?.title ?? "装机合集"} description={collection?.description}
      onClose={() => setBundle("")} footer={<Button variant="default" disabled={busy}
        onClick={follow}><BellPlus size={15} />批量关注更新</Button>}>
      {members.map(app => <div key={app.id} className="store-member">
        <SoftwareAvatar repository={app.repository} /><div><strong>{app.name}</strong><p>{app.tagline}</p></div>
        {controls(app, false, true)}
      </div>)}
    </Modal>
  </section>;
});
