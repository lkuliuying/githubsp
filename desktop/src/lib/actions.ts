import type { LinkSuggestion } from "./clipboard";
import { notify, request } from "@/lib/api";
import { openRepository } from "@/lib/navigation";
import type { useConfirm } from "@/components/common";

type Confirm = ReturnType<typeof useConfirm>;

/** 按关注规则自动选附件加入队列；选不出来时询问是否打开版本列表手动选。 */
export async function downloadFavorite(repository: string, confirm: Confirm) {
  try {
    await request("favoriteDownload", { repository });
    notify(`${repository} 已加入下载队列`, "success");
  } catch (reason) {
    const message = reason instanceof Error ? reason.message : String(reason);
    if (
      await confirm(
        "没能自动选出附件",
        `${message}\n\n可以打开版本列表手动选择要下载的附件。`,
        "手动选择",
      )
    )
      openRepository(repository);
  }
}

/** 返回快速输入框应保留的失败项。首次使用仍由新建下载选择目录。 */
export async function quickDownload(source: LinkSuggestion | null, target: string | null) {
  if (!source) {
    notify("请提供一个 GitHub 仓库、Release 页面，或每行一个附件直链。");
    return;
  }
  if (source.kind === "repository" || !target) {
    openRepository(source.source, source.kind === "repository");
    return "";
  }
  const urls = source.source.split("\n");
  const result = await request<{
    items: { status: string; message: string | null; input: string }[];
  }>("create", { urls, directory: target, route: null });
  const created = result.items.filter((item) => item.status === "created");
  const failed = result.items.filter((item) => item.status !== "created");
  if (failed.length)
    notify(
      `${created.length ? `已加入 ${created.length} 个，` : ""}${failed.length} 个没有加入：${failed[0].message ?? "请检查链接"}`,
      created.length ? "info" : "error",
    );
  else
    notify(
      `已加入下载队列，保存到「${target.split(/[\\/]/).filter(Boolean).pop() ?? target}」`,
      "success",
    );
  if (created.length) return failed.map(item => item.input).join("\n");
}
