import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { RAIL_MIN_WIDTH, Sparkline, useWideLayout } from "./PageRail";
import { bytes } from "@/lib/model";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it("拉伸跨过宽屏断点才切换布局，隐藏页面时保留原布局", () => {
  let measure!: () => void;
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: () => void) { measure = callback; }
    observe() {}
    disconnect() {}
  });
  const ref = { current: document.createElement("section") };
  const width = vi.spyOn(ref.current, "clientWidth", "get").mockReturnValue(RAIL_MIN_WIDTH - 1);
  const { result } = renderHook(() => useWideLayout(ref));
  expect(result.current).toBe(false);
  for (const size of [RAIL_MIN_WIDTH, RAIL_MIN_WIDTH + 1, 0, RAIL_MIN_WIDTH - 1]) {
    width.mockClear().mockReturnValue(size);
    act(measure);
    expect(width).toHaveBeenCalledTimes(1);
    expect(result.current).toBe(size === 0 || size >= RAIL_MIN_WIDTH);
  }
});

it("速度曲线的每段控制点和端点都在相邻样本范围内", () => {
  const values = [0, 100, 1, 0, -1, 20, 21, 95, 100, 10, 10, 0];
  const { container } = render(<Sparkline values={values} speed={0} />);
  const path = container.querySelector(".sparkline-line")!.getAttribute("d")!;
  const segments = path.split(" C").slice(1);
  expect(segments).toHaveLength(values.length - 1);
  const ys = values.map(v => 47 - 42 * Math.max(v, 0) / 100);
  segments.forEach((segment, i) => {
    const points = segment.split(" ").map(Number);
    expect(points[5]).toBeCloseTo(ys[i + 1]);
    for (const y of [points[1], points[3], points[5]]) {
      expect(y).toBeGreaterThanOrEqual(Math.min(ys[i], ys[i + 1]));
      expect(y).toBeLessThanOrEqual(Math.max(ys[i], ys[i + 1]));
    }
  });
});

it.each([.9, 1, 1.1, 1.25])("缩放 %s 时吸附到采样点，支持键盘并恢复实时速度", zoom => {
  const values = Array.from({ length: 60 }, (_, i) => i * 1024);
  render(<Sparkline values={values} speed={999} />);
  const chart = screen.getByRole("slider");
  vi.spyOn(chart, "getBoundingClientRect").mockReturnValue(new DOMRect(30, 0, 295 * zoom, 52));
  fireEvent.mouseMove(chart, { clientX: 30 + 205 * zoom });
  expect(screen.getByText(`18 秒前 · ${bytes(values[41])}/s`)).toBeTruthy();
  fireEvent.keyDown(chart, { key: "ArrowLeft" });
  expect(chart.getAttribute("aria-valuenow")).toBe("40");
  fireEvent.mouseLeave(chart);
  expect(screen.getByText(`${bytes(999)}/s`)).toBeTruthy();
});
