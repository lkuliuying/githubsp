import { navigate } from "@/lib/api";

export let pendingStoreApp = "";

export function openStoreApp(appIdOrRepo: string) {
  pendingStoreApp = appIdOrRepo.toLowerCase();
  navigate("store");
  window.dispatchEvent(new Event("githubsp:store"));
}

export function clearStoreTarget() {
  pendingStoreApp = "";
}

export const downloadDraft = {
  source: "",
  directory: "",
  route: "",
  autoload: false,
  latestOnly: false,
};

/** 新建下载输入框里当前的内容，剪贴板提示据此跳过已经填过的链接。 */
export const draftSource = () => downloadDraft.source.trim();

/** 打开新建下载并填入地址；仓库地址默认直接读取版本。 */
export function openRepository(repository: string, autoload = true, latestOnly = false) {
  const source = repository.trim();
  downloadDraft.source = /^https?:\/\//i.test(source) || /[\r\n]/.test(source)
    ? source
    : /^(?:www\.)?github\.com\//i.test(source)
      ? `https://${source}`
      : `https://github.com/${source}`;
  downloadDraft.autoload = autoload;
  downloadDraft.latestOnly = latestOnly;
  window.dispatchEvent(
    new CustomEvent("githubsp:repository", { detail: downloadDraft.source }),
  );
  navigate("new");
}
