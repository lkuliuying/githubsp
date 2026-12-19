import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { isEditableTarget } from "@/lib/clipboard";
import { Select } from "./select";

afterEach(cleanup);

const options = [
  { value: "", label: "全部分组" },
  { value: "off", label: "禁用分组", disabled: true },
  { value: "__EMPTY__", label: "工具" },
];

it("点击空值选项并保留同名哨兵值", async () => {
  const change = vi.fn();
  render(<Select value="__EMPTY__" options={options} aria-label="分组" onValueChange={change} />);
  const trigger = screen.getByRole("combobox", { name: "分组" });
  expect(trigger.textContent).toBe("工具");
  fireEvent.click(trigger);
  fireEvent.click(await screen.findByRole("option", { name: "禁用分组" }));
  expect(change).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("option", { name: "全部分组" }));
  expect(change).toHaveBeenCalledWith("");
});

it("键盘跳过禁用项，Esc 关闭并恢复焦点", async () => {
  const change = vi.fn();
  render(<Select value="" options={options} onValueChange={change} />);
  const trigger = screen.getByRole("combobox");
  expect(trigger.textContent).toBe("全部分组");
  expect(isEditableTarget(trigger)).toBe(true);
  fireEvent.keyDown(trigger, { key: "ArrowDown" });
  const first = await screen.findByRole("option", { name: "全部分组" });
  expect(isEditableTarget(first)).toBe(true);
  fireEvent.keyDown(first, { key: "ArrowDown" });
  const next = screen.getByRole("option", { name: "工具" });
  await waitFor(() => expect(document.activeElement).toBe(next));
  fireEvent.keyDown(next, { key: "Enter" });
  expect(change).toHaveBeenCalledWith("__EMPTY__");
  fireEvent.click(trigger);
  fireEvent.keyDown(await screen.findByRole("listbox"), { key: "Escape" });
  await waitFor(() => expect(document.activeElement).toBe(trigger));
  expect(screen.queryByRole("listbox")).toBeNull();
});

it("禁用时显示占位文本且不能展开", () => {
  render(<Select disabled value="" options={[]} placeholder="暂无版本" onValueChange={vi.fn()} />);
  const trigger = screen.getByRole("combobox");
  expect(trigger.textContent).toBe("暂无版本");
  expect(trigger.hasAttribute("disabled")).toBe(true);
  fireEvent.click(trigger);
  expect(screen.queryByRole("listbox")).toBeNull();
});
