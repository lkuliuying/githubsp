import type { ClipboardEvent } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { request } from "./api";
import { pasteSource } from "./pasteSource";

vi.mock("./api", () => ({ request: vi.fn() }));

afterEach(() => document.body.replaceChildren());

it.each(["changed", "detached", "newer", "prefix"])("异步粘贴保护 %s", async (scenario) => {
  const field = document.createElement("input");
  document.body.append(field);
  field.value = "https://github.com/";
  field.setSelectionRange(field.value.length, field.value.length);
  const apply = vi.fn();
  const event = {
    currentTarget: field,
    clipboardData: { getData: () => "o/r" },
    preventDefault: vi.fn(),
  } as unknown as ClipboardEvent<HTMLInputElement>;
  const source = "https://github.com/o/r";
  vi.mocked(request).mockResolvedValueOnce({ source });
  pasteSource(event, apply);
  if (scenario === "changed") field.value += "new";
  if (scenario === "detached") field.remove();
  if (scenario === "newer") {
    vi.mocked(request).mockResolvedValueOnce({ source: source + "2" });
    pasteSource(event, apply);
  }
  await new Promise((resolve) => setTimeout(resolve, 0));
  if (scenario === "newer") expect(apply).toHaveBeenCalledExactlyOnceWith(source + "2");
  else if (scenario === "prefix") expect(apply).toHaveBeenCalledExactlyOnceWith(source);
  else expect(apply).not.toHaveBeenCalled();
});
