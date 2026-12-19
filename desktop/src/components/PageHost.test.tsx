import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { PageHost } from "./PageHost";

afterEach(cleanup);

it("按导航顺序切页，隐藏页面保留输入值且不可交互", () => {
  const page = () => <input />;
  const pages = { store: page, queue: page, new: page, software: page, settings: page };
  const { container, rerender } = render(<PageHost view="queue" pages={pages} />);
  const active = () => container.querySelector<HTMLElement>(".page-frame:not([hidden])")!;
  const queue = active();
  queue.querySelector("input")!.value = "draft";
  rerender(<PageHost view="settings" pages={pages} />);
  expect(active().dataset.direction).toBe("down");
  expect(queue.hidden && queue.inert).toBe(true);
  rerender(<PageHost view="queue" pages={pages} />);
  expect(active()).toBe(queue);
  expect(queue.dataset.direction).toBe("up");
  expect(queue.inert).toBe(false);
  expect(queue.querySelector("input")!.value).toBe("draft");
});
