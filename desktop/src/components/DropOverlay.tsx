import { useEffect, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { ArrowDownToLine } from "lucide-react";
import { quickDownload } from "@/lib/actions";
import { notify, useWorkspaceSelector } from "@/lib/api";
import { FADE_VARIANTS, useOverlayMotion } from "@/lib/motion";
import { mixedAddresses, recognizeSource } from "@/lib/pasteSource";

export function DropOverlay() {
  const [shown, setShown] = useState(false);
  const { connected, directory } = useWorkspaceSelector(({ connected, snapshot }) => ({
    connected, directory: snapshot?.lastDirectory ?? null,
  }));
  const animation = useOverlayMotion(FADE_VARIANTS);

  useEffect(() => {
    let depth = 0;
    let internal = false;
    const reset = () => {
      depth = 0;
      internal = false;
      setShown(false);
    };
    const start = () => { internal = true; };
    const accepts = (event: DragEvent) => {
      const types = event.dataTransfer?.types;
      if (internal || !types) return false;
      // 禁止 WebView 将本地文件或外部地址当作导航目标。
      if (types.includes("Files")) {
        event.preventDefault();
        return false;
      }
      if (!types.includes("text/uri-list") && !types.includes("text/plain")) return false;
      event.preventDefault();
      return !document.querySelector('[role="dialog"], [role="alertdialog"], .is-dragging');
    };
    const enter = (event: DragEvent) => {
      if (accepts(event) && ++depth === 1) setShown(true);
    };
    const over = (event: DragEvent) => {
      if (accepts(event) && event.dataTransfer) event.dataTransfer.dropEffect = "copy";
    };
    const leave = () => {
      if (depth > 0 && --depth === 0) setShown(false);
    };
    const drop = async (event: DragEvent) => {
      const accepted = accepts(event);
      reset();
      if (!accepted || !event.dataTransfer) return;
      const data = event.dataTransfer;
      const text = data.getData("text/uri-list").split(/\r?\n/)
        .filter(line => !line.startsWith("#")).join("\n").trim() || data.getData("text/plain");
      if (!connected) return notify("请等待下载服务连接后再拖入链接。");
      try {
        const source = mixedAddresses(text) ? null : await recognizeSource(text);
        await quickDownload(source, directory);
      } catch (error) {
        notify(error instanceof Error ? error.message : String(error), "error");
      }
    };
    window.addEventListener("dragstart", start);
    window.addEventListener("dragend", reset);
    window.addEventListener("dragenter", enter);
    window.addEventListener("dragover", over);
    window.addEventListener("dragleave", leave);
    window.addEventListener("drop", drop);
    return () => {
      window.removeEventListener("dragstart", start);
      window.removeEventListener("dragend", reset);
      window.removeEventListener("dragenter", enter);
      window.removeEventListener("dragover", over);
      window.removeEventListener("dragleave", leave);
      window.removeEventListener("drop", drop);
    };
  }, [connected, directory]);

  return (
    <AnimatePresence>
      {shown && (
        <motion.div {...animation} className="drop-overlay" role="status">
          <ArrowDownToLine size={34} />
          松手即可解析或加入下载
        </motion.div>
      )}
    </AnimatePresence>
  );
}
