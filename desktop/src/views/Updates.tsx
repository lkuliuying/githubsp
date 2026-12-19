import { Select } from "@/components/ui/select";
import { useEffect, useMemo, useRef, useState } from "react";
import { RefreshCw } from "lucide-react";
import { Empty, useJob } from "@/components/common";
import { Pager, clampPage, usePageSize } from "@/components/Pager";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Modal } from "@/components/ui/dialog";
import { notify, request, useWorkspaceSelector } from "@/lib/api";
import { date, type UpdateEvent, type UpdatePage } from "@/lib/model";
import { Markdown } from "@/components/Markdown";

/** 「我的软件 → 更新动态」：按时间列出关注项目发现的新版本。 */
export function UpdateFeed({ active: shown }: { active: boolean }) {
  const { connected, watchRepos, favorites } = useWorkspaceSelector(
    (workspace) => ({
      connected: workspace.connected,
      watchRepos: workspace.snapshot?.watchState.repositories ?? null,
      favorites: workspace.snapshot?.favorites,
    }),
  );
  const latest = useMemo(
    () => favorites?.map((favorite) => `${favorite.repository}:${favorite.latest?.id}:${favorite.latest?.tag}`).join("|"),
    [favorites],
  );
  const [page, setPage] = useState<UpdatePage | null>(null);
  const [events, setEvents] = useState<UpdateEvent[]>([]);
  const [query, setQuery] = useState("");
  const [current, setCurrent] = useState(1);
  const [pageSize, setPageSize] = usePageSize("feed");
  const [group, setGroup] = useState("");
  const [selected, setSelected] = useState<UpdateEvent | null>(null);
  const summary = useWorkspaceSelector(s => selected && s.storeData?.index.apps.find(app =>
    app.repository.toLowerCase() === selected.repository.toLowerCase() &&
    app.latestSnapshot.tag === selected.release.tag)?.latestSnapshot.summaryZh);
  const [reading, setReading] = useState(false);
  const { busy, run, active } = useJob();
  const epoch = useRef(0);
  const detailEpoch = useRef(0);
  const [loading, setLoading] = useState(false);
  async function load(more = false) {
    const generation = ++epoch.current;
    setLoading(true);
    try {
      const next = await request<UpdatePage>("updates", {
        cursor: more ? page?.nextCursor : null,
        limit: 100,
        repository: null,
        recent: true,
      });
      if (!active.current || generation !== epoch.current) return;
      setPage(next);
      setEvents((old) => (more ? [...old, ...next.events] : next.events));
    } catch (error) {
      if (active.current && generation === epoch.current) notify(String(error), "error");
    } finally {
      if (active.current && generation === epoch.current) setLoading(false);
    }
  }
  useEffect(() => {
    if (shown && connected) void load();
    return () => {
      epoch.current++;
      setLoading(false);
    };
  }, [shown, connected, latest]);
  useEffect(() => {
    if (!shown || !connected) {
      detailEpoch.current++;
      setReading(false);
      setSelected(null);
    }
  }, [shown, connected]);
  async function detail(id: number) {
    const generation = ++detailEpoch.current;
    setReading(true);
    try {
      const event = await request<UpdateEvent>("updateDetail", { id });
      if (active.current && generation === detailEpoch.current) setSelected(event);
    } catch (error) {
      if (active.current && generation === detailEpoch.current) notify(String(error), "error");
    } finally {
      if (active.current && generation === detailEpoch.current) setReading(false);
    }
  }
  async function action(event: UpdateEvent, value: string) {
    const generation = epoch.current;
    await request("updateAction", { id: event.id, action: value });
    if (!active.current) return;
    if (generation !== epoch.current) {
      // 并发刷新可能读到操作前的状态，重新拉取最新列表。
      await load();
      return;
    }
    const fresh = await request<UpdateEvent>("updateDetail", { id: event.id });
    if (!active.current) return;
    setEvents((old) =>
      old.map((item) =>
        item.id === fresh.id ? { ...fresh, notes: null } : item,
      ),
    );
    setSelected((old) => (old?.id === fresh.id ? fresh : old));
  }
  const groups = useMemo(
    () => [
      ...new Set(
        Object.values(watchRepos ?? {})
          .map((entry) => entry.group)
          .filter((value): value is string => !!value),
      ),
    ],
    [watchRepos],
  );
  const filtered = useMemo(
    () =>
      events
        .filter((event) => {
          const labels = watchRepos?.[event.repository.toLowerCase()];
          return (
            (!group || labels?.group === group) &&
            `${event.repository} ${event.release.tag} ${labels?.tags?.join(" ") ?? ""}`
              .toLowerCase()
              .includes(query.toLowerCase())
          );
        })
        .sort((a, b) => b.id - a.id),
    [events, watchRepos, group, query],
  );
  const listPage = clampPage(current, filtered.length, pageSize);
  useEffect(() => {
    if (group && !groups.includes(group)) setGroup("");
    if (current !== listPage) setCurrent(listPage);
  }, [group, groups, current, listPage]);
  return (
    <div className="feed">
      <div className="sw-toolbar">
        <Input
          aria-label="搜索更新动态"
          placeholder="搜索项目、版本或标签"
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setCurrent(1);
          }}
        />
        {groups.length > 0 && (
          <Select size="sm"
            aria-label="按分组筛选更新动态"
            value={group}
            onValueChange={(next) => {
              setGroup(next);
              setCurrent(1);
            }}
            options={[{ value: "", label: "全部分组" }, ...groups.map((value) => ({ value, label: value }))]}
          />
        )}
        <Button
          size="sm"
          variant="ghost"
          disabled={busy || loading || !connected}
          onClick={() => void load()}
        >
          <RefreshCw size={14} />
          刷新
        </Button>
      </div>
      {!filtered.length ? (
        <Empty
          title={events.length ? "没有匹配的动态" : "还没有新版本动态"}
          description="关注项目后，之后发布的新版本会按时间出现在这里。"
        />
      ) : (
        <div className="update-list">
          {filtered
            .slice((listPage - 1) * pageSize, listPage * pageSize)
            .map((event) => (
            <article
              className={`update-row ${!event.seenAt && !event.skipped ? "is-unread" : ""}`}
              key={event.id}
            >
              <button
                className="update-open"
                disabled={reading || busy || !connected}
                onClick={() => void detail(event.id)}
              >
                {!event.seenAt && !event.skipped && (
                  <i className="unread-dot" aria-label="未读" />
                )}
                <strong>{event.repository.split("/").at(-1)}</strong>
                <span className="version-pill">{event.release.tag}</span>
                {event.prerelease && <small>预发布</small>}
                <small className="update-meta">
                  <span>{event.repository}</span>
                  <time>{date(event.release.publishedAt ?? event.discoveredAt)}</time>
                </small>
              </button>
              <div className="update-state">
                {event.skipped && <span>已忽略</span>}
                {event.downloadedTasks.length > 0 && <span>已下载</span>}
                {!event.metadataComplete && (
                  <span title="此版本来自降级更新源，附件列表可能不完整">
                    附件信息不完整
                  </span>
                )}
              </div>
              <div className="update-actions">
                {!event.seenAt && (
                  <Button
                    size="sm"
                    disabled={busy || reading || loading || !connected}
                    onClick={() => run(() => action(event, "seen"))}
                  >
                    标为已读
                  </Button>
                )}
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={busy || reading || loading || !connected}
                  onClick={() =>
                    run(() => action(event, event.skipped ? "unskip" : "skip"))
                  }
                >
                  {event.skipped ? "取消忽略" : "忽略此版本"}
                </Button>
              </div>
            </article>
          ))}
        </div>
      )}
      {(filtered.length > 0 || page?.hasMore) && (
        <Pager
          page={listPage}
          total={filtered.length}
          pageSize={pageSize}
          onPage={setCurrent}
          onPageSize={setPageSize}
          unit="条动态"
          extra={
            page?.hasMore &&
            listPage * pageSize >= filtered.length && (
              <Button size="sm" variant="ghost" disabled={busy || loading || !connected} onClick={() => void load(true)}>
                加载更早的动态
              </Button>
            )
          }
        />
      )}
      <Modal
        open={!!selected}
        busy={busy}
        onClose={() => {
          detailEpoch.current++;
          setSelected(null);
        }}
        title={
          selected
            ? `${selected.repository} · ${selected.release.tag}`
            : "版本详情"
        }
      >
        {selected && (
          <>
            <p className="form-note">
              {date(selected.release.publishedAt ?? selected.discoveredAt)}
            </p>
            {summary && <div className="store-note"><strong>中文更新要点</strong><p>{summary}</p></div>}
            <Markdown>
              {selected.notes ?? "没有获取到完整说明，请打开发布页查看。"}
            </Markdown>
            <Button
              onClick={() =>
                run(() => request("openLink", { url: selected.release.url }))
              }
            >
              打开发布页
            </Button>
          </>
        )}
      </Modal>
    </div>
  );
}
