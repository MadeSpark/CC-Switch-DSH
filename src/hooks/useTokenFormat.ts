import { useMemo } from "react";
import {
  formatTokenCount,
  formatTokenCountShort,
  resolveTokenUnit,
  TOKEN_UNITS,
  type TokenUnit,
} from "@/components/usage/format";
import { useSettingsQuery } from "@/lib/query";

// 单位制的解析和定义都在 format.ts，这里只负责把设置接进来，别处仍可从钩子导入
export { resolveTokenUnit, TOKEN_UNITS };
export type { TokenUnit };

/**
 * 用量 Token 数量的统一出口：用量面板、侧栏「今日」、会话阅读页都经这里。
 * 单位制（K/M/B ↔ 千/万/亿）跟着设置走；没设置或存了认不出的值时按国际缩写，
 * 独立渲染的组件测试因此还是老样子。
 */
export function useTokenFormat() {
  const { data: settings } = useSettingsQuery();
  // 设置里的 usageDisplay.tokenUnit → "intl" | "zh"，认不出的值回落 intl
  const tokenUnit = resolveTokenUnit(settings?.usageDisplay);

  return useMemo(
    () => ({
      tokenUnit,
      /** 表格和指标卡：最多 3 位有效数字，精确值自己放进 title */
      tokens: (value: unknown, locale?: string) =>
        formatTokenCount(value, locale, tokenUnit),
      /** 图表轴、悬停卡：不补零，0 和非法值写「0」 */
      tokensShort: (value: number, lang: string) =>
        formatTokenCountShort(value, lang, tokenUnit),
    }),
    [tokenUnit],
  );
}
