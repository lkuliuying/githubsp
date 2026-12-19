import type { ClipboardEvent } from "react";
import { request } from "./api";
import type { LinkSuggestion } from "./clipboard";
import { detectSource } from "./source";

export function recognizeSource(text: string) {
  return request<LinkSuggestion | null>("recognize", { text });
}

// 多行独立地址混用时不能让提取器默默丢弃仓库地址。
export function mixedAddresses(text: string) {
  const { kind, lines } = detectSource(text);
  return kind === "mixed" && lines.every(line =>
    /^(?:(?:https?:\/\/)?(?:www\.)?github\.com\/)?[\w.-]+\/[\w.-]+(?:\/\S*)?$/i.test(line),
  );
}

const generations = new WeakMap<HTMLElement, number>();

/**
 * 粘贴进地址输入框时，把整段简介、跳转链接、加速站链接等换成识别出的 GitHub 地址；
 * 识别不出时按原样粘贴。识别在 Rust 端完成，和剪贴板横幅用同一套规则。
 */
export function pasteSource(
  event: ClipboardEvent<HTMLTextAreaElement | HTMLInputElement>,
  apply: (value: string) => void,
) {
  const text = event.clipboardData.getData("text/plain");
  if (!text.trim()) return;
  const field = event.currentTarget;
  const original = field.value;
  const generation = (generations.get(field) ?? 0) + 1;
  generations.set(field, generation);
  const start = field.selectionStart ?? field.value.length;
  const end = field.selectionEnd ?? field.value.length;
  const before = field.value.slice(0, start);
  const after = field.value.slice(end);
  event.preventDefault();
  recognizeSource(text)
    .catch(() => null)
    .then((suggestion) => {
      if (!field.isConnected || field.value !== original || generations.get(field) !== generation) return;
      const source = suggestion?.source ?? text;
      const prefix = /^https?:\/\/(?:www\.)?github\.com\//i.test(source)
        ? before.replace(/https?:\/\/(?:(?:www\.)?github\.com\/)?$/i, "")
        : before;
      apply(prefix + source + after);
    });
}
