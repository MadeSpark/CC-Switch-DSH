import { useState, type ReactNode } from "react";
import { Check } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { cn } from "@/lib/utils";

/** Radix Select 不收空值：Default 下拉用哨兵表示「不写覆盖」。 */
const AUTO_DEFAULT_LEVEL = "__auto__";

/**
 * 排好的档位列表压成更短的标签：连续三段以上合并成「首个 → 末个」，短段保持
 * 原样。非规范顺序或含未知档位时原样逗号拼接，避免暗示出没选的档位。
 */
export function formatReasoningLevelRangeLabel(
  levels: string[],
  canonical: readonly string[],
): string {
  const positions = levels.map((level) => canonical.indexOf(level));
  const ordered = positions.every(
    (position, index) =>
      position >= 0 && (index === 0 || position > positions[index - 1]),
  );
  if (!ordered) return levels.join(", ");

  const parts: string[] = [];
  let runStart = 0;
  for (let index = 1; index <= levels.length; index++) {
    if (
      index < levels.length &&
      positions[index] === positions[index - 1] + 1
    ) {
      continue;
    }
    const run = levels.slice(runStart, index);
    if (run.length >= 3) {
      parts.push(`${run[0]} → ${run[run.length - 1]}`);
    } else {
      parts.push(...run);
    }
    runStart = index;
  }
  return parts.join(", ");
}

export interface ReasoningLevelsPanelProps {
  /** 可选的档位（按展示顺序）。选中但不在列表里的档位由调用方自己拼进来。 */
  levels: readonly string[];
  selected: readonly string[];
  onToggle: (level: string) => void;
  searchPlaceholder: string;
  emptyLabel: string;
  /** 覆盖默认的搜索列表正文（例如「继承目录能力」的说明）。 */
  body?: ReactNode;
  /** 搜索列表上方的附加控件（DSH 的模式下拉、Trae 的参数名）。 */
  header?: ReactNode;
  /** 列表下方的附加控件（DSH 的 API 参数值编辑器）。 */
  footer?: ReactNode;
  /** 允许填任意档位名（Trae 的自定义 reasoning 参数值）。 */
  allowCustom?: boolean;
  customPlaceholder?: string;
  addLabel?: string;
  onAddLevel?: (level: string) => void;
  /** 有值时显示「默认档位」下拉（Codex）。 */
  defaultLevel?: string;
  onDefaultLevelChange?: (level: string | undefined) => void;
  defaultLevelLabel?: string;
  defaultLevelPlaceholder?: string;
}

/**
 * Codex 思考等级窗口的正文，抽出来给多处复用：可搜索的多选档位列表、可选的
 * 自定义档位输入、可选的默认档位下拉，以及插在列表上下的额外控件。外观与
 * Codex 原始实现一致。
 */
export function ReasoningLevelsPanel({
  levels,
  selected,
  onToggle,
  searchPlaceholder,
  emptyLabel,
  body,
  header,
  footer,
  allowCustom = false,
  customPlaceholder,
  addLabel,
  onAddLevel,
  defaultLevel,
  onDefaultLevelChange,
  defaultLevelLabel,
  defaultLevelPlaceholder,
}: ReasoningLevelsPanelProps) {
  const [custom, setCustom] = useState("");

  const submitCustom = () => {
    const value = custom.trim();
    if (!value || !onAddLevel) return;
    onAddLevel(value);
    setCustom("");
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {header && (
        <div className="shrink-0 border-b border-border p-2">{header}</div>
      )}

      {body ?? (
        <Command className="min-h-0 flex-1">
          <CommandInput placeholder={searchPlaceholder} />
          <CommandList>
            <CommandEmpty>{emptyLabel}</CommandEmpty>
            <CommandGroup>
              {levels.map((level) => {
                const isSelected = selected.includes(level);
                return (
                  <CommandItem
                    key={level}
                    value={level}
                    onSelect={() => onToggle(level)}
                    data-checked={isSelected ? "true" : "false"}
                  >
                    <Check
                      className={cn(
                        "mr-2 h-4 w-4",
                        isSelected ? "opacity-100" : "opacity-0",
                      )}
                    />
                    <span className="flex-1">{level}</span>
                  </CommandItem>
                );
              })}
            </CommandGroup>
          </CommandList>
        </Command>
      )}

      {allowCustom && onAddLevel && (
        <div className="flex shrink-0 items-center gap-1 border-t border-border p-2">
          <Input
            value={custom}
            onChange={(event) => setCustom(event.target.value)}
            onKeyDown={(event) => {
              if (event.key !== "Enter") return;
              event.preventDefault();
              submitCustom();
            }}
            placeholder={customPlaceholder}
            aria-label={addLabel}
            className="h-8"
          />
          <Button
            type="button"
            variant="neutral"
            size="compact"
            onClick={submitCustom}
            disabled={!custom.trim()}
          >
            {addLabel}
          </Button>
        </div>
      )}

      {onDefaultLevelChange && selected.length > 0 && (
        <div className="shrink-0 border-t border-border p-2">
          <span className="text-xs text-fg-2">{defaultLevelLabel}</span>
          <Select
            value={defaultLevel ?? AUTO_DEFAULT_LEVEL}
            onValueChange={(value) =>
              onDefaultLevelChange(
                value === AUTO_DEFAULT_LEVEL ? undefined : value,
              )
            }
          >
            <SelectTrigger className="mt-1 h-8 w-full">
              <SelectValue placeholder={defaultLevelPlaceholder} />
            </SelectTrigger>
            {/* 必须盖过外层 z-[1000] 的 Popover：SelectContent 默认的
                z-[100] 会在下拉向上翻转时把选项画到面板后面。 */}
            <SelectContent className="z-[1100]">
              <SelectItem value={AUTO_DEFAULT_LEVEL}>
                {defaultLevelPlaceholder}
              </SelectItem>
              {selected.map((level) => (
                <SelectItem key={level} value={level}>
                  {level}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      )}

      {footer && (
        <div className="shrink-0 border-t border-border p-2">{footer}</div>
      )}
    </div>
  );
}
