import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { Modal } from "./dialog";

afterEach(cleanup);

it("忙碌时禁止 Esc 和按钮关闭，退场后归还焦点并释放背景", async () => {
  const close = vi.fn();
  const dialog = (open: boolean, busy = false) => (
    <>
      <button type="button">打开</button>
      <Modal title="选项" open={open} busy={busy} onClose={close}>
        <input aria-label="输入" />
      </Modal>
    </>
  );
  const { rerender } = render(dialog(false));
  const trigger = screen.getByText("打开");
  trigger.focus();
  rerender(dialog(true, true));
  expect(screen.getByRole("dialog").contains(document.activeElement)).toBe(true);
  fireEvent.keyDown(document, { key: "Escape" });
  fireEvent.click(screen.getByRole("button", { name: "关闭对话框" }));
  expect(close).not.toHaveBeenCalled();
  rerender(dialog(true));
  fireEvent.keyDown(document, { key: "Escape" });
  expect(close).toHaveBeenCalledTimes(1);
  rerender(dialog(false));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() => expect(document.activeElement).toBe(trigger));
  expect(document.body.style.pointerEvents).not.toBe("none");
});
