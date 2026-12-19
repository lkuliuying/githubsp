// 逐帧积分改编自 yetone/magpie navTopGo/navTopStep（MIT，Copyright (c) 2026 yetone）；
// 「选中底色在标签间滑动」的交互参考 cult-ui direction-aware-tabs / halo-segmented（MIT）。
// 固定来源及许可见 THIRD_PARTY_NOTICES.md。
import { useLayoutEffect, useRef, useState } from "react";
import { SPRING_SNAPPY } from "./motion";

const k = SPRING_SNAPPY.stiffness / SPRING_SNAPPY.mass;
const c = SPRING_SNAPPY.damping / SPRING_SNAPPY.mass;

type Axis = "x" | "y";

type ThumbState = {
  pos: number;
  size: number;
  vp: number;
  vs: number;
  at: number;
  raf: number;
  seen: boolean;
  moving: boolean;
  key: string | null | undefined;
};

const prefersReduced = () =>
  document.documentElement.classList.contains("reduce-motion") ||
  matchMedia("(prefers-reduced-motion: reduce)").matches;

const measure = (row: HTMLElement, axis: Axis) =>
  axis === "x" ? [row.offsetLeft, row.offsetWidth] : [row.offsetTop, row.offsetHeight];

const paint = (el: HTMLElement, s: ThumbState, axis: Axis) => {
  el.style.transform = axis === "x" ? `translateX(${s.pos}px)` : `translateY(${s.pos}px)`;
  el.style[axis === "x" ? "width" : "height"] = `${s.size}px`;
};

/** 直接把滑块放到选中项上；隐藏页面里尺寸是 0，先隐藏，等可见后由 ResizeObserver 再就位。 */
const put = (box: HTMLElement, el: HTMLElement, s: ThumbState, axis: Axis, selector: string) => {
  const row = box.querySelector<HTMLElement>(selector);
  if (!row || !row.offsetWidth) {
    el.style.opacity = "0";
    s.seen = false;
    return;
  }
  [s.pos, s.size] = measure(row, axis);
  s.vp = s.vs = 0;
  el.style.opacity = "1";
  s.seen = true;
  paint(el, s, axis);
};

/**
 * 让一个滑块（thumb）跟随容器里当前选中的子元素，用弹簧动画移动并改变尺寸。
 * - `active` 变化时触发动画；首帧、隐藏页面或减少动态效果时直接就位。
 * - 容器需要 `position: relative`，子元素的 offsetParent 就是容器。
 * - 没有选中项时滑块隐藏。
 * - `root`、`thumb` 是回调 ref：容器条件渲染、切页后重新挂载时，观察器和位置都会跟着新节点重建。
 */
export function useSpringThumb<R extends HTMLElement = HTMLDivElement>(
  active: string | null | undefined,
  {
    axis = "x",
    selector = ":scope > .selected",
    reduced,
  }: { axis?: Axis; selector?: string; reduced?: boolean } = {},
) {
  const [box, root] = useState<R | null>(null);
  const [el, thumb] = useState<HTMLSpanElement | null>(null);
  const state = useRef<ThumbState>({
    pos: 0,
    size: 0,
    vp: 0,
    vs: 0,
    at: 0,
    raf: 0,
    seen: false,
    moving: false,
    key: active,
  });

  // 观察器只随容器节点重建，不在每次快照刷新时拆卸重建。
  // 计数角标出现或消失会改变按钮宽度，子元素增减（比如「异常」筛选出现）也要跟上。
  useLayoutEffect(() => {
    if (!box || !el) return;
    const s = state.current;
    s.seen = false;
    const resize = new ResizeObserver(() => {
      if (!s.moving) put(box, el, s, axis, selector);
    });
    const observeChildren = () => {
      resize.disconnect();
      resize.observe(box);
      for (const child of Array.from(box.children)) {
        if (child !== el) resize.observe(child);
      }
    };
    observeChildren();
    const mutation = new MutationObserver(() => {
      observeChildren();
      if (!s.moving) put(box, el, s, axis, selector);
    });
    mutation.observe(box, { childList: true });
    return () => {
      mutation.disconnect();
      resize.disconnect();
    };
  }, [box, el, axis, selector]);

  // 仅在选中项、容器节点或动画参数变化时重新定位/弹簧动画，避免无关重渲染引起强制回流。
  useLayoutEffect(() => {
    if (!box || !el) return;
    const s = state.current;
    const step = (now: number) => {
      const row = box.querySelector<HTMLElement>(selector);
      if (!row) {
        s.raf = 0;
        s.moving = false;
        return put(box, el, s, axis, selector);
      }
      const dt = Math.min(1 / 30, Math.max(0, (now - s.at) / 1000));
      s.at = now;
      const [pos, size] = measure(row, axis);
      for (let i = 0, d = dt / 4; i < 4; i++) {
        s.vp += (k * (pos - s.pos) - c * s.vp) * d;
        s.pos += s.vp * d;
        s.vs += (k * (size - s.size) - c * s.vs) * d;
        s.size += s.vs * d;
      }
      if (
        Math.abs(pos - s.pos) < 0.25 &&
        Math.abs(s.vp) < 4 &&
        Math.abs(size - s.size) < 0.25 &&
        Math.abs(s.vs) < 4
      ) {
        s.raf = 0;
        s.moving = false;
        put(box, el, s, axis, selector);
        return;
      }
      paint(el, s, axis);
      s.raf = requestAnimationFrame(step);
    };
    const changed = s.key !== active;
    s.key = active;
    if (!s.seen || (reduced ?? prefersReduced())) {
      s.moving = false;
      put(box, el, s, axis, selector);
    } else if (changed || s.moving) {
      s.moving = true;
      s.at = performance.now();
      s.raf = requestAnimationFrame(step);
    } else {
      put(box, el, s, axis, selector);
    }
    return () => {
      cancelAnimationFrame(s.raf);
      s.raf = 0;
    };
  }, [box, el, active, reduced, axis, selector]);
  return { root, thumb };
}
