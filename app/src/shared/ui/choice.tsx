import { ChevronDown } from "lucide-react";
import { cn } from "@/shared/lib/utils";
import { Button } from "./button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from "./dropdown-menu";

export interface ChoiceOption {
  value: string;
  label: string;
}

/**
 * Single choice from a short list: a menu button with radio items. Used instead
 * of a select because WebKit reports a CSP `style-src-attr` violation whenever a
 * native <select> is created, and Radix Select always creates a hidden one
 * (M0-04 finding 9, M2-01).
 */
export function Choice({
  id,
  label,
  value,
  options,
  onChange,
  placeholder = "—",
  className,
}: {
  id?: string;
  /** Field name; the accessible name also carries the current value. */
  label: string;
  value: string | null;
  options: ChoiceOption[];
  onChange: (value: string) => void;
  placeholder?: string;
  className?: string;
}) {
  const current = options.find((o) => o.value === value);
  const shown = current?.label ?? placeholder;
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          id={id}
          type="button"
          variant="outline"
          size="sm"
          aria-label={`${label}: ${shown}`}
          className={cn("w-48 justify-between font-normal", className)}
        >
          <span className="truncate">{shown}</span>
          <ChevronDown className="size-4 opacity-60" aria-hidden />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="min-w-(--radix-dropdown-menu-trigger-width)">
        <DropdownMenuRadioGroup value={value ?? ""} onValueChange={onChange}>
          {options.map((o) => (
            <DropdownMenuRadioItem key={o.value} value={o.value}>
              {o.label}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
