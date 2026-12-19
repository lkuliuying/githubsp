import { useContext } from "react";
import { MotionConfigContext, type Variants } from "motion/react";

export const SPRING_SNAPPY = { type: "spring", stiffness: 520, damping: 38, mass: 0.8 } as const;
export const SPRING_SMOOTH = { type: "spring", stiffness: 360, damping: 36, mass: 1 } as const;
export const EASE_TIGHT = [0.2, 0.85, 0.25, 1] as const;
export const OVERLAY_TRANSITION = { duration: 0.18, ease: EASE_TIGHT };
export const EXIT_TRANSITION = { duration: 0.13, ease: EASE_TIGHT };

function overlay(y: number): Variants {
  return {
    hidden: { opacity: 0, scale: 0.97, y },
    visible: { opacity: 1, scale: 1, y: 0, transition: OVERLAY_TRANSITION },
    exit: { opacity: 0, scale: 0.97, y, transition: EXIT_TRANSITION },
  };
}

export const MODAL_VARIANTS = overlay(4);
export const POPOVER_VARIANTS = overlay(-4);
export const TOAST_VARIANTS = overlay(-4);
export const FADE_VARIANTS = {
  hidden: { opacity: 0 },
  visible: { opacity: 1, transition: OVERLAY_TRANSITION },
  exit: { opacity: 0, transition: EXIT_TRANSITION },
};
export const BANNER_VARIANTS = {
  hidden: { opacity: 0, height: 0 },
  visible: { opacity: 1, height: "auto", transition: OVERLAY_TRANSITION },
  exit: { opacity: 0, height: 0, transition: EXIT_TRANSITION },
};

// Motion 的 reducedMotion 仍允许高度和透明度动画，减少动态效果时一并跳过。
export function useMotionDisabled() {
  return useContext(MotionConfigContext).reducedMotion === "always";
}

export function useOverlayMotion(variants: Variants) {
  const reduced = useMotionDisabled();
  return reduced ? {} : { variants, initial: "hidden", animate: "visible", exit: "exit" };
}

export function transitionThemeWithCircle(
  triggerEl: HTMLElement | null,
  apply: () => void,
  reduced: boolean,
) {
  if (reduced || !triggerEl || !document.startViewTransition) return apply();
  const root = document.documentElement;
  const rect = triggerEl.getBoundingClientRect();
  const zoom = Number(getComputedStyle(root).getPropertyValue("--ui-zoom")) || 1;
  // rect 和视口都已包含 zoom。统一到布局坐标后用百分比定位，避免快照再缩放一次。
  const width = innerWidth / zoom;
  const height = innerHeight / zoom;
  const x = (rect.left + rect.width / 2) / zoom;
  const y = (rect.top + rect.height / 2) / zoom;
  const center = `${100 * x / width}% ${100 * y / height}%`;
  const radius = Math.hypot(Math.max(x, width - x), Math.max(y, height - y));
  // circle() 的百分比参考长度为归一化对角线。
  const end = Math.ceil(100 * Math.SQRT2 * radius / Math.hypot(width, height));
  try {
    const transition = document.startViewTransition(apply);
    void transition.ready.then(() => {
      root.animate(
        { clipPath: [`circle(0% at ${center})`, `circle(${end}% at ${center})`] },
        { duration: 320, easing: `cubic-bezier(${EASE_TIGHT})`, pseudoElement: "::view-transition-new(root)" },
      );
    }).catch(() => {
      // 连续切换时浏览器会跳过上一次过渡，更新回调仍会执行。
    });
  } catch {
    apply();
  }
}
