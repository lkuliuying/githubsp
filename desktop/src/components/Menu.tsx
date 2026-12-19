import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, motion } from "motion/react";
import { POPOVER_VARIANTS, useOverlayMotion } from "@/lib/motion";
import { MoreHorizontal } from "lucide-react";
import { Button } from "./ui/button";

export interface MenuItem {
  label: string;
  onSelect(): void;
  icon?: ReactNode;
  disabled?: boolean;
  danger?: boolean;
}

/** 轻量的「⋯」操作菜单：点击外部或按 Esc 关闭，方向键在项目间移动。 */
export function Menu({
  label,
  items,
  disabled = false,
}: {
  label: string;
  items: (MenuItem | false | null | undefined)[];
  disabled?: boolean;
}) {
  const animation = useOverlayMotion(POPOVER_VARIANTS);
  const [open, setOpen] = useState(false);
  const list = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const shown = items.filter((item): item is MenuItem => !!item);
  useLayoutEffect(() => {
    if (!open) return;
    const el = list.current;
    const button = trigger.current;
    if (disabled || !el || !button) {
      setOpen(false);
      return;
    }
    el.inert = false;
    el.removeAttribute("aria-hidden");
    const rect = button.getBoundingClientRect();
    // 按钮按压和菜单入场都会缩放，优先使用应用设置的布局比例。
    const zoom = Number(document.documentElement.style.getPropertyValue("--ui-zoom"))
      || (button.offsetWidth ? rect.width / button.offsetWidth : 1) || 1;
    const bottom = Math.max(8, Math.min(innerHeight - 8, rect.bottom + 4));
    const top = Math.min(innerHeight - 8, Math.max(8, rect.top - 4));
    const below = innerHeight - bottom - 8;
    const above = top - 8;
    el.style.maxHeight = "";
    const up = el.offsetHeight * zoom > below && above > below;
    el.classList.toggle("is-up", up);
    el.style.maxHeight = `${Math.max(0, up ? above : below) / zoom}px`;
    el.style.maxWidth = `${(innerWidth - 16) / zoom}px`;
    const left = Math.max(8, Math.min(rect.right, innerWidth - 8) - el.offsetWidth * zoom);
    el.style.left = `${left / zoom}px`;
    el.style.top = `${up ? top / zoom - el.offsetHeight : bottom / zoom}px`;
    const hide = () => setOpen(false);
    const outside = (event: Event) => {
      if (!button.contains(event.target as Node) && !el.contains(event.target as Node)) hide();
    };
    const scroll = (event: Event) => {
      if (event.target !== el) hide();
    };
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("focusin", outside);
    window.addEventListener("scroll", scroll, true);
    window.addEventListener("resize", hide);
    window.addEventListener("blur", hide);
    el.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')?.focus({ preventScroll: true });
    return () => {
      el.inert = true;
      el.setAttribute("aria-hidden", "true");
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("focusin", outside);
      window.removeEventListener("scroll", scroll, true);
      window.removeEventListener("resize", hide);
      window.removeEventListener("blur", hide);
    };
  }, [open, disabled, shown.length]);
  const close = () => {
    setOpen(false);
    trigger.current?.focus();
  };
  return (
    <div
      className="menu"
      onBlur={(event) => {
        if (!trigger.current?.contains(event.relatedTarget) && !list.current?.contains(event.relatedTarget))
          setOpen(false);
      }}
      onKeyDown={(event) => {
        if (!open) return;
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          close();
        }
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          const buttons = [
            ...(list.current?.querySelectorAll<HTMLButtonElement>(
              '[role="menuitem"]:not(:disabled)',
            ) ?? []),
          ];
          const index = buttons.indexOf(
            document.activeElement as HTMLButtonElement,
          );
          const step = event.key === "ArrowDown" ? 1 : -1;
          buttons[(index + step + buttons.length) % buttons.length]?.focus();
        }
      }}
    >
      <Button
        ref={trigger}
        size="icon"
        variant="ghost"
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={open}
        disabled={disabled}
        onClick={() => setOpen(!open)}
      >
        <MoreHorizontal size={16} />
      </Button>
      {createPortal(
        <AnimatePresence>
          {open && !disabled && (
            <motion.div {...animation} ref={list} className="menu-list" role="menu" aria-label={label}>
              {shown.map((item) => (
                <button
                  key={item.label}
                  role="menuitem"
                  className={item.danger ? "danger-text" : ""}
                  disabled={item.disabled}
                  onClick={() => {
                    close();
                    item.onSelect();
                  }}
                >
                  {item.icon}
                  {item.label}
                </button>
              ))}
            </motion.div>
          )}
        </AnimatePresence>,
        document.body,
      )}
    </div>
  );
}
