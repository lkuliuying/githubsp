import { useEffect, useState } from "react";
import { navigate, notify, refreshInstalledApps, request, useWorkspaceSelector } from "@/lib/api";
import { bytes, defaultStoreSettings, type HostHardware, type InstallJob, type InstalledApp, type InstallMode,
  type InstallResolution, type StorePreviewInstallResult } from "@/lib/model";
import { openRepository } from "@/lib/navigation";
import { Busy, ErrorBox, Toggle, useConfirm, useJob } from "./common";
import { Button } from "./ui/button";
import { Modal } from "./ui/dialog";

export function Hardware({ hardware }: { hardware: HostHardware }) {
  return <div className="store-copy">
    <strong>{hardware.arch} · {hardware.memoryGb} GB 物理内存</strong>
    {hardware.gpus.map((gpu, i) => <p key={i}>{gpu.name} · {gpu.vramMb == null ? "显存未知" : `显存 ${gpu.vramMb} MB`}</p>)}
    {!hardware.gpus.length && <p>未检测到显卡信息</p>}
  </div>;
}

export const installable = (filename: string) => /\.(exe|msi|msix|zip)$/i.test(filename);
export const inProgress = (job: InstallJob) =>
  !["completed", "failed", "cancelled"].includes(job.stage);

export const jobLabels = {
  downloading: "下载后自动安装",
  verifying: "正在校验",
  installing: "正在解压并创建快捷方式",
  ready_to_launch: "待启动安装向导",
  completed: "安装完成",
  failed: "安装失败",
  cancelled: "安装已取消",
};

const modes = {
  installer: "安装程序向导",
  portable_zip: "便携免安装 · 自动解压",
  portable_exe: "便携免安装 · 单文件",
};

export function useInstalledActions() {
  const confirm = useConfirm();
  const { busy, run } = useJob();
  return {
    busy,
    open: (appId: string) => run(() => request("launchInstalledApp", { appId })),
    folder: (appId: string) => run(() => request("openInstalledDir", { appId })),
    uninstall: (app: InstalledApp) => run(async () => {
      if (!await confirm("卸载软件？",
        `将删除 ${app.displayName} 的当前和历史版本目录及快捷方式。请先备份目录内的个人数据。\n${app.installDir ?? ""}`,
        "卸载软件")) return;
      const { warnings } = await request<{ warnings: string[] }>("uninstallInstalledApp", { appId: app.appId });
      notify(warnings.length ? `已卸载，${warnings.join("、")}` : "已卸载软件", warnings.length ? "info" : "success");
      await refreshInstalledApps();
    }),
  };
}

export function LaunchInstaller({ taskId, label = "启动安装向导" }: { taskId: string; label?: string }) {
  const { busy, run } = useJob();
  return <Button size="sm" variant="default" disabled={busy}
    onClick={() => run(() => request("launchInstaller", { taskId }))}>{label}</Button>;
}

export function InstallerBanner() {
  const jobs = useWorkspaceSelector(s => s.installJobs);
  const [later, setLater] = useState<Record<string, number>>({});
  const job = jobs.find(j => j.stage === "ready_to_launch" && later[j.taskId] !== j.updatedAt);
  if (!job) return null;
  return <div className="store-banner" role="status">
    <span><strong>{job.displayName} · {job.versionTag}</strong> 安装程序已就绪。
      {job.verification === "unverified" && "缺少发布方摘要，请确认来源和签名。"}</span>
    <LaunchInstaller taskId={job.taskId} />
    <Button variant="ghost" size="sm" onClick={() => setLater({ ...later, [job.taskId]: job.updatedAt })}>暂不</Button>
  </div>;
}

export function LocalInstall({ taskId, label, rerun = false }: { taskId: string; label: string; rerun?: boolean }) {
  const { busy, run } = useJob();
  return <Button size="sm" disabled={busy} onClick={() => run(async () => {
    const job = await request<InstallJob>("installCompletedTask", {
      taskId, ...(rerun && { mode: "installer", autoLaunchInstaller: true }),
    });
    if (job.stage === "failed") notify(job.message, "error");
    else if (job.stage === "completed") notify(job.message, "success");
  })}><span>{busy ? "处理中…" : label}</span></Button>;
}

interface Target {
  repository: string;
  id?: string;
  name: string;
}

export function InstallButton({ app, mode, label = "一键安装", onManual }: {
  app: Target; mode?: InstallMode; label?: string; onManual?: () => void;
}) {
  const [open, setOpen] = useState(false);
  return <>
    <Button variant="default" size="sm" onClick={() => setOpen(true)}><span>{label}</span></Button>
    {open && <InstallDialog key={app.repository} app={app} mode={mode} close={() => setOpen(false)} onManual={onManual} />}
  </>;
}

function InstallDialog({ app, mode, close, onManual }: {
  app: Target; mode?: InstallMode; close(): void; onManual?: () => void;
}) {
  const { repository, id: appId } = app;
  const settings = useWorkspaceSelector(s => s.snapshot?.settings.store ?? defaultStoreSettings);
  const [desktop, setDesktop] = useState(settings.createDesktopShortcut);
  const [start, setStart] = useState(settings.createStartMenuShortcut);
  const [watch, setWatch] = useState(true);
  const [preview, setPreview] = useState<StorePreviewInstallResult>();
  const [choice, setChoice] = useState<InstallResolution>();
  const [error, setError] = useState("");
  const { busy, run } = useJob();
  useEffect(() => {
    let active = true;
    request<StorePreviewInstallResult>("storePreviewInstall", { repository, appId, mode })
      .then(result => {
        if (!active) return;
        setPreview(result);
        setChoice(result.resolution);
      })
      .catch(reason => { if (active) setError(String(reason)); });
    return () => { active = false; };
  }, [repository, appId, mode]);

  const install = () => run(async () => {
    if (!choice || !preview) return;
    try {
      const result = await request<{ watchError: string | null }>("storeInstall", {
        repository, appId: preview.appId, displayName: app.name, mode: choice.mode,
        watchRepo: watch, autoLaunchInstaller: false,
        ...(choice.mode !== "installer" && { createDesktopShortcut: desktop, createStartMenuShortcut: start }),
      });
      close();
      if (result.watchError) notify(`已加入下载队列，关注失败：${result.watchError}`, "error");
      else notify(`${app.name} 已加入下载队列`, "success");
    } catch (reason) {
      setError(String(reason));
    }
  });

  return <Modal open busy={busy} title={`安装 ${app.name}`} description={repository} onClose={close}
    footer={<>
      <Button disabled={busy} variant="ghost" onClick={() => {
        close();
        onManual?.();
        openRepository(repository);
      }}>改为仅下载 / 手动选附件</Button>
      <Button disabled={busy} onClick={close}>取消</Button>
      <Button disabled={busy || !choice} variant="default" onClick={install}>{busy ? "正在提交…" : "开始安装"}</Button>
    </>}>
    {error && <ErrorBox text={error} />}
    {!preview && !error && <Busy text="正在读取最新版本与 Windows 附件…" />}
    {preview && choice && <div className="store-copy">
      <strong>推荐版本 {preview.versionTag} · {bytes(choice.asset.size)}</strong>
      <p>{choice.asset.name}</p>
      <div className="store-actions">
        {[preview.resolution, ...preview.alternatives].map(item =>
          <Button key={item.mode} size="sm" aria-pressed={choice.mode === item.mode}
            disabled={busy} variant={choice.mode === item.mode ? "default" : "outline"}
            onClick={() => { setChoice(item); setError(""); }}>{modes[item.mode]}</Button>)}
      </div>
      <p>{choice.reason}</p>
      {choice.hardwareNote && <div className="store-note">{choice.hardwareNote}</div>}
      {choice.mode === "installer" ? <p>下载后会提示你启动安装向导，安装与卸载由 Windows 管理。</p> : <>
        <Toggle title="创建桌面快捷方式" checked={desktop} onChange={setDesktop} disabled={busy} />
        <Toggle title="创建开始菜单快捷方式" checked={start} onChange={setStart} disabled={busy} />
      </>}
      <Toggle title="同时关注后续更新" checked={watch} onChange={setWatch} disabled={busy} />
      {(preview.smartScreenMessage || choice.smartScreenTip) && <div className="store-note">
        {preview.smartScreenMessage || "Windows SmartScreen 可能提示未知发布者。请核对来源与签名，无法确认时请取消。"}
      </div>}
    </div>}
  </Modal>;
}

export function JobButton({ job }: { job: InstallJob }) {
  if (job.stage === "ready_to_launch") return <LaunchInstaller taskId={job.taskId} label="启动安装" />;
  return <Button size="sm" onClick={() => navigate("queue")}>
    {job.stage === "downloading" ? "下载中" : job.stage === "installing" ? "安装中" : "校验中"} · 查看队列
  </Button>;
}
