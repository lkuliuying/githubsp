import { act, cleanup, renderHook } from "@testing-library/react";
import type { PointerEvent } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { useDragSort } from "./useDragSort";

afterEach(cleanup);

function startDrag(zoom: number) {
  const onMove = vi.fn();
  const { result, rerender } = renderHook(
    (ids: string[]) => useDragSort({ ids, disabled: false, onMove, onStep: vi.fn() }),
    { initialProps: ["a", "b"] },
  );
  const rows = ["a", "b"].map((id, i) => {
    const row = document.createElement("div");
    Object.defineProperty(row, "offsetHeight", { value: 40 });
    row.getBoundingClientRect = () => new DOMRect(0, 40 * i * zoom, 100, 40 * zoom);
    result.current.register(id)(row);
    return row;
  });
  const handle = result.current.handle("a");
  const event = {
    button: 0, pointerId: 1, clientY: 0, preventDefault: vi.fn(),
    currentTarget: { setPointerCapture: vi.fn(), hasPointerCapture: () => false },
  } as unknown as PointerEvent<HTMLElement>;
  act(() => handle.onPointerDown(event));
  act(() => handle.onPointerMove({ ...event, clientY: 60 }));
  return { handle, event, onMove, rows, rerender, result };
}

it.each([0.9, 1, 1.1, 1.25])("缩放 %s 下拖动和让位只换算一次", (zoom) => {
  const { handle, event, onMove, rows } = startDrag(zoom);
  expect(rows[0].style.transform).toBe("translateY(40px)");
  expect(rows[1].style.transform).toBe("translateY(-40px)");
  act(() => handle.onPointerMove({ ...event, clientY: 20 * zoom }));
  expect(rows[0].style.transform).toBe("translateY(20px)");
  act(() => handle.onPointerMove({ ...event, clientY: 60 }));
  act(() => handle.onPointerUp(event));
  expect(onMove).toHaveBeenCalledExactlyOnceWith("a", 1);
});

it.each(["queue", "capture"])("队列变化或失去捕获只取消拖动 %s", (reason) => {
  const { handle, event, onMove, rows, rerender, result } = startDrag(1);
  rerender(["a", "b"]);
  expect(result.current.dragging).toBe("a");
  if (reason === "queue") rerender(["b", "a"]);
  else act(() => handle.onLostPointerCapture(event));
  expect(result.current.dragging).toBeNull();
  act(() => handle.onPointerUp(event));
  expect(rows[0].style.transform).toBe("");
  expect(onMove).not.toHaveBeenCalled();
});
