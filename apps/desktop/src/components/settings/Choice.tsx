import { useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import { ArrowDown01Icon } from "@hugeicons/core-free-icons";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";

export function Choice<Value extends string>({
  label,
  value,
  placeholder,
  disabled = false,
  options,
  onValueChange,
}: {
  label: string;
  value: Value;
  placeholder?: string;
  disabled?: boolean;
  options: readonly { value: Value; label: string; description?: string; disabled?: boolean }[];
  onValueChange: (value: Value) => void;
}) {
  const [open, setOpen] = useState(false);
  const current = options.find((option) => option.value === value);
  const hasDescriptions = options.some((option) => Boolean(option.description));
  return (
    <DropdownMenu
      open={disabled ? false : open}
      onOpenChange={(next) => !disabled && setOpen(next)}
    >
      <DropdownMenuTrigger
        render={
          <Button
            variant="outline"
            size="sm"
            disabled={disabled}
            aria-label={label}
            className="max-w-56"
          />
        }
      >
        <span className={current ? "truncate" : "truncate text-muted-foreground"}>
          {current?.label ?? placeholder}
        </span>
        <HugeiconsIcon icon={ArrowDown01Icon} strokeWidth={1.5} />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className={hasDescriptions ? "w-72" : "w-max"}>
        <DropdownMenuRadioGroup
          value={value}
          onValueChange={(next) => {
            setOpen(false);
            onValueChange(next as Value);
          }}
        >
          {options.map((option) => (
            <DropdownMenuRadioItem
              key={option.value}
              value={option.value}
              disabled={option.disabled}
              className={option.description ? "items-start" : undefined}
            >
              {option.description ? (
                <span className="flex flex-col gap-0.5 py-0.5">
                  <span>{option.label}</span>
                  <span className="text-xs leading-snug text-muted-foreground">
                    {option.description}
                  </span>
                </span>
              ) : (
                option.label
              )}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
