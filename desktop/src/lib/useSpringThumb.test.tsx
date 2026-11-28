import { act, cleanup, render } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { useSpringThumb } from "./useSpringThumb";

const originals = new Map<string, PropertyDescriptor | undefined>();

beforeEach(() => {
  // happy-dom 不做布局：给按钮一个固定尺寸，位置按在父元素里的序号排开。
  const proto = HTMLElement.prototype;
  const fake: Record<string, (this: HTMLElement) => number> = {
    offsetWidth: () => 40,
    offsetHeight: () => 20,
    offsetTop: () => 0,
    offsetLeft(this: HTMLElement) {
      return this.parentElement ? Array.from(this.parentElement.children).indexOf(this) * 40 : 0;
    },
  };
  for (const [key, get] of Object.entries(fake)) {
    originals.set(key, Object.getOwnPropertyDescriptor(proto, key));
    Object.defineProperty(proto, key, { configurable: true, get });
  }
});

afterEach(() => {
  cleanup();
  for (const [key, descriptor] of originals) {
    if (descriptor) Object.defineProperty(HTMLElement.prototype, key, descriptor);
    else delete (HTMLElement.prototype as unknown as Record<string, unknown>)[key];
  }
  originals.clear();
});

let setShow: (value: boolean) => void = () => {};
let setSelected: (value: string) => void = () => {};

function Segmented() {
  const [show, showSet] = useState(false);
  const [selected, selectedSet] = useState("a");
  setShow = showSet;
  setSelected = selectedSet;
  const thumb = useSpringThumb(selected, { reduced: true });
  if (!show) return null;
  return (
    <div ref={thumb.root}>
      <span data-testid="thumb" ref={thumb.thumb} />
      <button type="button" className={selected === "a" ? "selected" : ""}>
        a
      </button>
      <button type="button" className={selected === "b" ? "selected" : ""}>
        b
      </button>
    </div>
  );
}

describe("useSpringThumb", () => {
  it("容器晚于选中项出现时滑块仍然就位", () => {
    const view = render(<Segmented />);
    act(() => setShow(true));
    const thumb = view.getByTestId("thumb");
    expect(thumb.style.opacity).toBe("1");
    expect(thumb.style.transform).toBe("translateX(40px)");
  });

  it("容器卸载后重新挂载，滑块跟着新节点就位并继续跟随选中项", () => {
    const view = render(<Segmented />);
    act(() => setShow(true));
    act(() => setShow(false));
    act(() => setShow(true));
    expect(view.getByTestId("thumb").style.opacity).toBe("1");
    act(() => setSelected("b"));
    expect(view.getByTestId("thumb").style.transform).toBe("translateX(80px)");
  });
});
