import { useLayoutEffect, useRef } from "react";
import { EASE_TIGHT, useMotionDisabled } from "./motion";
import { useZoom } from "./zoom";

export function useFlipList(ids: string[], filter: string, disabled: boolean) {
  const ref = useRef<HTMLDivElement>(null);
  const previous = useRef(new Map<string, number>());
  const lastFilter = useRef(filter);
  const entering = useRef(false);
  const reduced = useMotionDisabled();
  const zoom = useZoom();
  const order = ids.join("\0");

  useLayoutEffect(() => {
    const list = ref.current;
    if (!list) return;
    if (filter !== lastFilter.current) {
      lastFilter.current = filter;
      entering.current = true;
      previous.current.clear();
    }
    if (reduced || disabled || !list.animate) {
      previous.current.clear();
      entering.current = false;
      return;
    }
    const rows = list.querySelectorAll<HTMLElement>("[data-task-id]");
    const animations: Animation[] = [];
    const next = new Map<string, number>();
    const origin = list.getBoundingClientRect().top;
    const scale = Number(getComputedStyle(document.documentElement).getPropertyValue("--ui-zoom")) || zoom / 100;
    const easing = `cubic-bezier(${EASE_TIGHT})`;
    // 相对滚动内容测量，滚动或整个面板移动不会计入行位移。
    for (const row of rows) {
      next.set(row.dataset.taskId!, (row.getBoundingClientRect().top - origin) / scale + list.scrollTop);
    }
    rows.forEach((row, i) => {
      const id = row.dataset.taskId!;
      const from = previous.current.get(id);
      const dy = from === undefined ? 0 : from - next.get(id)!;
      if (entering.current) {
        animations.push(row.animate(
          [{ opacity: 0, translate: "0 4px" }, { opacity: 1, translate: "0 0" }],
          { duration: 160, delay: Math.min(i, 7) * 15, easing, fill: "backwards" },
        ));
      } else if (dy && filter !== "done") {
        animations.push(row.animate(
          [{ translate: `0 ${dy}px` }, { translate: "0 0" }],
          { duration: 180, easing },
        ));
      }
    });
    if (rows.length) entering.current = false;
    previous.current = next;
    return () => { for (const animation of animations) animation.cancel(); };
  }, [order, filter, disabled, reduced, zoom]);
  return ref;
}
