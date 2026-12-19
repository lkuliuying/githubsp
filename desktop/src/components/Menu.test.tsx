import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { Menu } from "./Menu";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const items = [{ label: "操作", onSelect: vi.fn() }];

it.each([0.9, 1, 1.1, 1.25])("缩放 %s 时菜单脱离短列表，在窗口边缘向上展开", (zoom) => {
  const { container } = render(<div className="task-list"><Menu label="更多" items={items} /></div>);
  const button = screen.getByRole("button");
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(100);
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(100);
  const y = innerHeight - 50;
  vi.spyOn(button, "getBoundingClientRect").mockReturnValue(new DOMRect(200, y, 100 * zoom, 32 * zoom));
  fireEvent.click(button);
  const menu = screen.getByRole("menu");
  expect(menu.parentElement).toBe(document.body);
  expect(parseFloat(menu.style.top)).toBeCloseTo((y - 4) / zoom - 100);
  expect(parseFloat(menu.style.left)).toBeCloseTo(200 / zoom);
  fireEvent.scroll(container.firstChild!);
  expect(screen.queryByRole("menu")).toBeNull();
});

it("菜单在焦点移出、窗口缩放或禁用时关闭", () => {
  const { rerender } = render(<Menu label="更多" items={items} />);
  const trigger = screen.getByRole("button");
  fireEvent.click(trigger);
  expect(document.activeElement).toBe(screen.getByRole("menuitem"));
  fireEvent.focusIn(document.body);
  expect(screen.queryByRole("menu")).toBeNull();
  fireEvent.click(trigger);
  fireEvent.resize(window);
  expect(screen.queryByRole("menu")).toBeNull();
  fireEvent.click(trigger);
  rerender(<Menu label="更多" items={items} disabled />);
  expect(screen.queryByRole("menu")).toBeNull();
});

it("方向键循环并跳过禁用项，Esc 关闭后焦点回到触发按钮", () => {
  render(<Menu label="更多" items={[
    ...items,
    { label: "不可用", disabled: true, onSelect: vi.fn() },
    { label: "末项", onSelect: vi.fn() },
  ]} />);
  const trigger = screen.getByRole("button");
  fireEvent.click(trigger);
  const [first, , last] = screen.getAllByRole("menuitem");
  fireEvent.keyDown(first, { key: "ArrowUp" });
  expect(document.activeElement).toBe(last);
  fireEvent.keyDown(last, { key: "ArrowDown" });
  expect(document.activeElement).toBe(first);
  fireEvent.keyDown(first, { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(trigger);
});
