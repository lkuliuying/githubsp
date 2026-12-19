import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { Sparkline } from "./PageRail";
import { bytes } from "@/lib/model";

afterEach(cleanup);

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
