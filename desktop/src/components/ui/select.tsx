import * as Radix from "@radix-ui/react-select";
import { Check, ChevronDown } from "lucide-react";
import { useId } from "react";

type SelectProps = {
  id?: string;
  "aria-label"?: string;
  value: string;
  onValueChange(value: string): void;
  options: { value: string; label: string; disabled?: boolean }[];
  placeholder?: string;
  disabled?: boolean;
  size?: "default" | "sm";
  className?: string;
};

export function Select({
  id,
  "aria-label": label,
  value,
  onValueChange,
  options,
  placeholder,
  disabled,
  size = "default",
  className = "",
}: SelectProps) {
  let empty = useId();
  while (options.some((option) => option.value === empty)) empty += "_";
  const selected = value === "" && options.some((option) => !option.value) ? empty : value;
  return (
    <Radix.Root
      value={selected}
      disabled={disabled}
      onValueChange={(next) => onValueChange(next === empty ? "" : next)}
    >
      <Radix.Trigger
        id={id}
        aria-label={label}
        className={`select-trigger select-${size} ${className}`}
      >
        <Radix.Value placeholder={placeholder} />
        <Radix.Icon asChild>
          <ChevronDown size={14} />
        </Radix.Icon>
      </Radix.Trigger>
      <Radix.Portal>
        <Radix.Content
          className="select-content"
          position="popper"
          align="end"
          sideOffset={5}
          collisionPadding={8}
        >
          <Radix.Viewport>
            {options.map((option) => (
              <Radix.Item
                className="select-item"
                key={option.value}
                value={option.value || empty}
                disabled={option.disabled}
              >
                <Radix.ItemText>{option.label}</Radix.ItemText>
                <Radix.ItemIndicator>
                  <Check size={14} />
                </Radix.ItemIndicator>
              </Radix.Item>
            ))}
          </Radix.Viewport>
        </Radix.Content>
      </Radix.Portal>
    </Radix.Root>
  );
}
