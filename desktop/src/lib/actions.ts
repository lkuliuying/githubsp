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
