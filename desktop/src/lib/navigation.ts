import { navigate } from "@/lib/api";

export const downloadDraft = {
  source: "",
  directory: "",
  route: "",
  autoload: false,
};

/** 新建下载输入框里当前的内容，剪贴板提示据此跳过已经填过的链接。 */
export const draftSource = () => downloadDraft.source.trim();

/** 打开新建下载并填入地址；仓库地址默认直接读取版本。 */
export function openRepository(repository: string, autoload = true) {
  const source = repository.trim();
  downloadDraft.source = /^https?:\/\//i.test(source) || /[\r\n]/.test(source)
    ? source
    : /^(?:www\.)?github\.com\//i.test(source)
      ? `https://${source}`
      : `https://github.com/${source}`;
  downloadDraft.autoload = autoload;
  window.dispatchEvent(
    new CustomEvent("githubsp:repository", { detail: downloadDraft.source }),
  );
  navigate("new");
}
