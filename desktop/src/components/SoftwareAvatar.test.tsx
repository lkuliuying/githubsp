import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { request } from "@/lib/api";
import { SoftwareAvatar } from "./SoftwareAvatar";

vi.mock("@/lib/api", () => ({ request: vi.fn() }));
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

it("首帧展示稳定配色与更新角标，同一 owner 只请求一次，解码后再淡入", async () => {
  vi.mocked(request).mockResolvedValue({ dataUrl: "data:image/png;base64,iVBORw0KGgo=" });
  const { container } = render(
    <>
      <SoftwareAvatar repository="GitHub/test-app" update />
      <SoftwareAvatar repository="github/another" />
    </>,
  );
  const badge = screen.getByText("TA");
  expect(badge.dataset.tone).toMatch(/^[0-7]$/);
  expect(badge.dataset.update).toBe("true");
  expect(container.querySelector("img")).toBeNull();
  expect(request).toHaveBeenCalledExactlyOnceWith("ownerAvatar", { owner: "github" });
  const images = await screen.findAllByAltText("");
  expect(images).toHaveLength(2);
  fireEvent.load(images[0]);
  expect(images[0].className).toBe("loaded");
  fireEvent.error(images[1]);
  expect(screen.getByText("A").querySelector("img")).toBeNull();
});

it("网络失败或无结果时保留徽标", async () => {
  vi.mocked(request)
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValueOnce({ dataUrl: null });
  await act(async () => {
    render(
      <>
        <SoftwareAvatar repository="org/demo" />
        <SoftwareAvatar repository="team/sample" />
      </>,
    );
  });
  expect(screen.getByText("D")).toBeTruthy();
  expect(screen.getByText("S")).toBeTruthy();
  expect(screen.queryByAltText("")).toBeNull();
});
