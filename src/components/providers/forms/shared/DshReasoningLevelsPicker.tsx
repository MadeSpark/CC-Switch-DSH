import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, ChevronDown } from "lucide-react";
import { HoverTip } from "@/components/ui/hover-tip";
import { fieldClass } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import { PI_THINKING_LEVELS } from "@/config/piThinkingProfiles";
import { cn } from "@/lib/utils";
import { isReasoningEffortMap } from "../helpers/opencodeFormUtils";

const DSH_THINKING_LEVELS = PI_THINKING_LEVELS as readonly string[];

/** DSH 的默认档位表，与后端和旧版专用表单播种的档位一致。 */
const DEFAULT_DSH_EFFORTS: Record<string, string | null> = {
  off: null,
  low: "low",
  medium: "medium",
  high: "high",
};

/** 和 Codex 的档位摘要同一套折叠规则，但按 DSH 自己的七档排序。 */
export function formatDshReasoningLevelsLabel(levels: string[]): string {
  const positions = levels.map((level) => DSH_THINKING_LEVELS.indexOf(level));
  const ordered = positions.every(
    (position, index) =>
      position >= 0 && (index === 0 || position > positions[index - 1]),
  );
  if (!ordered) return levels.join(", ");

  const parts: string[] = [];
  let runStart = 0;
  for (let index = 1; index <= levels.length; index += 1) {
    const continues =
      index < levels.length && positions[index] === positions[index - 1] + 1;
    if (continues) continue;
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

function canonicalEfforts(
  efforts: Record<string, string | null>,
): Record<string, string | null> {
  const next: Record<string, string | null> = {};
  for (const level of DSH_THINKING_LEVELS) {
    if (level in efforts) next[level] = efforts[level];
  }
  return next;
}

type DshReasoningEfforts = false | Record<string, string | null>;

export interface DshReasoningLevelsPickerProps {
  value: unknown;
  onChange: (next: DshReasoningEfforts | undefined) => void;
  ariaLabel?: string;
}

/**
 * DSH 模型行里的思考等级：与 Codex 相同位置、同样外观的多选下拉，保留
 * DSH 原生的三种形态（继承目录 / 不支持思考 / 自定义档位映射）。档位的
 * wire 值只增删对应的键，配置里已有的自定义参数值原样保留。
 */
export function DshReasoningLevelsPicker({
  value,
  onChange,
  ariaLabel,
}: DshReasoningLevelsPickerProps) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const efforts = isReasoningEffortMap(value) ? value : undefined;
  const disabled = value === false;
  const selected = efforts
    ? DSH_THINKING_LEVELS.filter((level) => level in efforts)
    : [];
  const mode =
    value === undefined ? "inherit" : disabled ? "disabled" : "custom";

  const triggerLabel =
    value === undefined
      ? t("dshReasoning.notSet", { defaultValue: "Not set" })
      : disabled
        ? t("dshReasoning.disabled", { defaultValue: "Disabled" })
        : selected.length > 0
          ? formatDshReasoningLevelsLabel(selected)
          : t("dshReasoning.notSet", { defaultValue: "Not set" });

  const toggle = (level: string) => {
    if (!efforts) {
      if (level === "off") {
        // 没有思考档位时取消思考；其余档位直接建立只含该档的自定义表。
        onChange(false);
        return;
      }
      onChange({ [level]: level });
      return;
    }

    const next = canonicalEfforts(efforts);
    if (level in next) {
      const remainingLevels = DSH_THINKING_LEVELS.filter(
        (item) => item in next,
      );
      if (
        level !== "off" &&
        remainingLevels.filter((item) => item !== "off").length === 1
      ) {
        return;
      }
      delete next[level];
    } else {
      next[level] = level === "off" ? null : level;
    }

    onChange(Object.keys(next).length > 0 ? next : undefined);
  };

  const changeMode = (nextMode: string) => {
    if (nextMode === "inherit") onChange(undefined);
    else if (nextMode === "disabled") onChange(false);
    else
      onChange(
        efforts ? canonicalEfforts(efforts) : { ...DEFAULT_DSH_EFFORTS },
      );
  };

  return (
    <Popover modal open={open} onOpenChange={setOpen}>
      <HoverTip content={selected.length > 0 ? selected.join(", ") : undefined}>
        <PopoverTrigger asChild>
          <button
            type="button"
            role="combobox"
            aria-expanded={open}
            aria-label={ariaLabel ?? t("dshReasoning.label")}
            className={cn(
              fieldClass,
              "flex h-9 w-full items-center justify-between gap-1 whitespace-nowrap text-start text-caption data-[state=open]:border-ring data-[state=open]:ring-[3px] data-[state=open]:ring-ring/20",
            )}
          >
            <span
              className={cn("truncate", selected.length === 0 && "text-fg-3")}
            >
              {triggerLabel}
            </span>
            <ChevronDown className="h-4 w-4 shrink-0 opacity-50" />
          </button>
        </PopoverTrigger>
      </HoverTip>
      <PopoverContent
        side="bottom"
        align="start"
        sideOffset={6}
        avoidCollisions
        collisionPadding={8}
        className="z-[1000] flex max-h-[var(--radix-popover-content-available-height)] w-64 flex-col p-0 border-border"
      >
        <Command className="min-h-0 flex-1">
          <CommandInput
            placeholder={t("dshReasoning.search", {
              defaultValue: "Search reasoning levels...",
            })}
          />
          <CommandList>
            <CommandEmpty>
              {t("dshReasoning.empty", { defaultValue: "No levels" })}
            </CommandEmpty>
            <CommandGroup>
              {DSH_THINKING_LEVELS.map((level) => {
                const checked = selected.includes(level);
                const lastStrength =
                  checked &&
                  level !== "off" &&
                  selected.filter((item) => item !== "off").length === 1;
                return (
                  <CommandItem
                    key={level}
                    value={level}
                    disabled={lastStrength}
                    onSelect={() => toggle(level)}
                  >
                    <Check
                      className={cn(
                        "mr-2 h-4 w-4",
                        checked ? "opacity-100" : "opacity-0",
                      )}
                    />
                    <span className="flex-1">{level}</span>
                  </CommandItem>
                );
              })}
            </CommandGroup>
          </CommandList>
        </Command>
        <div className="shrink-0 border-t border-border p-2">
          <span className="text-xs text-fg-2">
            {t("dshReasoning.mode", { defaultValue: "Reasoning support" })}
          </span>
          <Select value={mode} onValueChange={changeMode}>
            <SelectTrigger
              aria-label={t("dshReasoning.mode", {
                defaultValue: "Reasoning support",
              })}
              className="mt-1 h-8 w-full"
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent className="z-[1100]">
              <SelectItem value="inherit">
                {t("dshReasoning.modeInherit", {
                  defaultValue: "Follow model catalog (default)",
                })}
              </SelectItem>
              <SelectItem value="disabled">
                {t("dshReasoning.modeDisabled", {
                  defaultValue: "No reasoning",
                })}
              </SelectItem>
              <SelectItem value="custom">
                {t("dshReasoning.modeCustom", {
                  defaultValue: "Custom levels",
                })}
              </SelectItem>
            </SelectContent>
          </Select>
        </div>
      </PopoverContent>
    </Popover>
  );
}
