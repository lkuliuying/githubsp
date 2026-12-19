import { afterEach, expect, it, vi } from "vitest";
import { transitionThemeWithCircle } from "./motion";
import { ZOOM_LEVELS } from "./zoom";

const root = document.documentElement;
const button = document.createElement("button");

afterEach(() => {
  root.style.removeProperty("--ui-zoom");
  Reflect.deleteProperty(document, "startViewTransition");
  Reflect.deleteProperty(root, "animate");
  vi.restoreAllMocks();
});

it.each(ZOOM_LEVELS)("缩放 %i%% 时扩散圆心对齐按钮，终点覆盖最远角", async (level) => {
  const zoom = level / 100;
  root.style.setProperty("--ui-zoom", String(zoom));
  const rect = new DOMRect(innerWidth - 180 * zoom, 9 * zoom, 32 * zoom, 32 * zoom);
  vi.spyOn(button, "getBoundingClientRect").mockReturnValue(rect);
  const animate = vi.fn();
  Object.assign(root, { animate });
  Object.assign(document, {
    startViewTransition: (apply: () => void) => {
      apply();
      return { ready: Promise.resolve() };
    },
  });
  const apply = vi.fn();
  transitionThemeWithCircle(button, apply, false);
  await Promise.resolve();
  expect(apply).toHaveBeenCalledTimes(1);
  const [{ clipPath }, options] = animate.mock.calls[0];
  expect(options.pseudoElement).toBe("::view-transition-new(root)");
  const [radius, cx, cy] = clipPath[1].match(/[0-9.]+/g).map(Number);
  const x = cx * innerWidth / 100;
  const y = cy * innerHeight / 100;
  expect(x).toBeCloseTo(rect.left + rect.width / 2);
  expect(y).toBeCloseTo(rect.top + rect.height / 2);
  expect(radius * Math.hypot(innerWidth, innerHeight) / Math.SQRT2 / 100)
    .toBeGreaterThanOrEqual(Math.hypot(x, innerHeight - y));
});

it("旧环境和减少动态效果都同步应用外观", () => {
  const apply = vi.fn();
  Object.assign(document, { startViewTransition: undefined });
  transitionThemeWithCircle(button, apply, false);
  expect(apply).toHaveBeenCalledTimes(1);
  const startViewTransition = vi.fn();
  Object.assign(document, { startViewTransition });
  transitionThemeWithCircle(button, apply, true);
  expect(startViewTransition).not.toHaveBeenCalled();
  expect(apply).toHaveBeenCalledTimes(2);
});
