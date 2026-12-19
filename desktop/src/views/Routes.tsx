import { useState } from "react";
import { Zap, RefreshCw } from "lucide-react";
import { request, useWorkspaceSelector } from "@/lib/api";
import { bytes, date } from "@/lib/model";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useJob } from "@/components/common";

/** 设置 → 网络 → 线路检测：比较 GitHub 直连和加速线路的可用性与速度。 */
export function RouteCheck() {
  const { diagnostics, diagnosing, connected } = useWorkspaceSelector(
    ({ snapshot, connected }) => ({
      diagnostics: snapshot?.diagnostics,
      diagnosing: !!snapshot?.diagnosing,
      connected,
    }),
  );
  const [url, setUrl] = useState("");
  const { busy, run } = useJob();
  const reports = [...(diagnostics ?? [])].sort(
    (a, b) => Number(b.available) - Number(a.available) || b.bytesPerSecond - a.bytesPerSecond,
  );
  const peak = reports[0]?.available ? reports[0].bytesPerSecond : 0;
  return (
    <div className="route-check">
      <div className="input-row">
        <Input
          id="probe-url"
          aria-label="测试用的附件地址"
          placeholder="附件链接（留空使用默认附件）"
          value={url}
          onChange={(e) => setUrl(e.target.value)}
          disabled={!connected || busy || diagnosing}
        />
        <Button
          variant="default"
          disabled={!connected || busy || diagnosing}
          onClick={() => run(() => request("diagnose", { url: url.trim() }))}
        >
          <RefreshCw size={15} className={diagnosing ? "spin" : ""} />
          {diagnosing ? "正在检测…" : "开始检测"}
        </Button>
      </div>
      {reports.length > 0 && (
        <ul className="route-results" aria-label="线路检测结果" aria-busy={diagnosing}>
          {reports.map((report, index) => {
            const fastest = index === 0 && report.available;
            const pending = diagnosing && !report.checkedAt;
            const ratio = report.available && peak > 0 ? report.bytesPerSecond / peak : 0;
            return (
              <li key={report.id} className={fastest ? "route-card fastest" : "route-card"}>
                <div className="route-name">
                  <strong title={report.name}>{report.name}</strong>
                  {fastest && (
                    <span className="route-best">
                      <Zap size={12} />
                      最快
                    </span>
                  )}
                </div>
                <span
                  className={`status ${!report.checkedAt ? "" : report.available ? "status-completed" : "status-failed"}`}
                >
                  {pending
                    ? "检测中…"
                    : !report.checkedAt
                      ? "尚未检测"
                      : report.available
                        ? "可用"
                        : "不可用"}
                </span>
                <strong className="route-speed">
                  {report.available ? `${bytes(report.bytesPerSecond)}/s` : "—"}
                </strong>
                <small>{report.checkedAt ? date(report.checkedAt) : "—"}</small>
                <div
                  className={pending ? "route-meter scanning" : "route-meter"}
                  aria-hidden="true"
                >
                  <i style={{ transform: `scaleX(${ratio})` }} />
                </div>
                {!!report.checkedAt && !report.available && report.error && (
                  <small className="route-error">{report.error}</small>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}
