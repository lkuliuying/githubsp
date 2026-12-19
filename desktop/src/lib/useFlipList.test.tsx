import { cleanup, render } from "@testing-library/react";
import { MotionConfig } from "motion/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useFlipList } from "./useFlipList";

const animate = vi.fn<(_frames: Keyframe[], _options: KeyframeAnimationOptions) => { cancel(): void }>(() => ({ cancel: vi.fn() }));
function Rows({ ids, dragging = false, filter = "unfinished" }: {
  ids: string[]; dragging?: boolean; filter?: string;
}) {
  const ref = useFlipList(ids, filter, dragging);
  return <div ref={ref}>{ids.map(id => <article key={id} data-task-id={id} />)}</div>;
}

beforeEach(() => {
  animate.mockClear();
  Object.defineProperty(Element.prototype, "animate", { configurable: true, value: animate });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function(this: HTMLElement) {
    const zoom = Number(document.documentElement.style.getPropertyValue("--ui-zoom")) || 1;
    return new DOMRect(0, this.previousElementSibling ? 60 * zoom : 0, 100, 60 * zoom);
  });
});
afterEach(() => {
  cleanup();
  document.documentElement.style.removeProperty("--ui-zoom");
  Reflect.deleteProperty(Element.prototype, "animate");
  vi.restoreAllMocks();
});

it.each([.9, 1, 1.1, 1.25])("缩放 %s 下的位移使用布局像素", zoom => {
  document.documentElement.style.setProperty("--ui-zoom", String(zoom));
  const { rerender } = render(<Rows ids={["a"]} />);
  rerender(<Rows ids={["b", "a"]} />);
  const [frames, options] = animate.mock.calls[0];
  expect(Number.parseFloat(String(frames[0].translate).split(" ")[1])).toBeCloseTo(-60);
  expect(options.duration).toBe(180);
  rerender(<Rows ids={["a"]} dragging />);
  rerender(<Rows ids={["a", "b"]} />);
  expect(animate).toHaveBeenCalledTimes(1);
});

it("减少动态效果时跳过位移与筛选入场", () => {
  const { rerender } = render(<MotionConfig reducedMotion="always"><Rows ids={["a"]} /></MotionConfig>);
  rerender(<MotionConfig reducedMotion="always"><Rows ids={["b", "a"]} /></MotionConfig>);
  rerender(<MotionConfig reducedMotion="always"><Rows filter="paused" ids={["a"]} /></MotionConfig>);
  expect(animate).not.toHaveBeenCalled();
});

it("切换筛选时交错延迟封顶于第八行", () => {
  const { rerender } = render(<Rows ids={[]} />);
  rerender(<Rows filter="done" ids={[]} />);
  rerender(<Rows filter="done" ids={Array.from({length: 10}, (_, i) => String(i))} />);
  expect(animate).toHaveBeenLastCalledWith(expect.anything(), expect.objectContaining({ delay: 105, duration: 160 }));
});
