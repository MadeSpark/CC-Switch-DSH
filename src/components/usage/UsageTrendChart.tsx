import {
  type CSSProperties,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { flushSync } from "react-dom";
import { useTranslation } from "react-i18next";
import {
  Area,
  AreaChart,
  Bar,
  BarChart,
  Cell,
  CartesianGrid,
  Pie,
  PieChart,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import { useModelStats, useUsageTrends } from "@/lib/query/usage";
import { Loader2 } from "lucide-react";
import {
  fmtInt,
  type TokenUnit,
  formatHitRatePercent,
  getLocaleFromLanguage,
  parseFiniteNumber,
  resolveTrendChartType,
  type TrendChartType,
} from "./format";
import {
  isSubDayUsageGranularity,
  resolveUsageRange,
  USAGE_GRANULARITY_LABELS,
  type UsageGranularity,
} from "@/lib/usageRange";
import type { UsageRangeSelection } from "@/types/usage";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import { useTokenFormat } from "@/hooks/useTokenFormat";
import { useSettingsQuery } from "@/lib/query";
import type { UsageMetric } from "./rememberedChoice";
import {
  USAGE_TREND_MAX_MODEL_ROWS,
  USAGE_TREND_MODEL_COLORS,
  USAGE_TREND_OTHER_MODEL_COLOR,
  UsageTrendTooltip,
  getModelTrendColor,
  type UsageTrendModelStatLike,
} from "./UsageTrendTooltip";

interface UsageTrendChartProps {
  range: UsageRangeSelection;
  /** 画哪个指标：由上方指标条选 */
  metric: UsageMetric;
  appType?: string;
  providerName?: string;
  /** undefined = 全部模型；有值 = 单个模型（tooltip 不再拆模型区） */
  model?: string;
  /**
   * 趋势桶的时间粒度。10m / 30m / 1h / 6h / 12h 用「日期 + 时:分」标签，1d 只显示日期。
   * 缺省时保持旧行为：不发 bucketSeconds，跨度 ≤ 24h 按小时、否则按天。
   */
  granularity?: UsageGranularity;
  refreshIntervalMs: number;
  /** 嵌在热力图折叠抽屉里时收紧外边距，避免与外层卡片留白叠加 */
  embedded?: boolean;
  /** 用量页筛选栏直接切换的样式；缺省沿用设置里的 trendChartType */
  chartType?: TrendChartType;
}

export interface UsageTrendStatLike {
  date: string;
  requestCount?: number;
  totalInputTokens: number;
  totalOutputTokens: number;
  totalCacheCreationTokens: number;
  totalCacheReadTokens: number;
  totalCost: string | number;
  /** 仅「全部模型」时后端才给：按模型拆分的 token 总量 */
  models?: UsageTrendModelStatLike[];
}

export interface UsageTrendChartPoint {
  /** Unique category key for Recharts — must not collide across years. */
  xKey: string;
  rawDate: string;
  /** Short tick label shown on the X axis. */
  label: string;
  /** Fuller label used by the tooltip. */
  tooltipLabel: string;
  hour: number;
  inputTokens: number;
  outputTokens: number;
  cacheCreationTokens: number;
  cacheReadTokens: number;
  /** 请求数（「请求」指标） */
  requests: number;
  /** 真实消耗 Tokens = 新增输入 + 输出 + 缓存写入 + 缓存命中（和指标卡同口径） */
  tokens: number;
  cost: number | null;
  /** 缓存命中率（0–1）= 缓存命中 ÷（新增输入 + 缓存写入 + 缓存命中），和指标条同口径；没有输入时为 null */
  hitRate: number | null;
  /** 仅「全部模型」时非空：按模型拆分的 token 总量 */
  models?: UsageTrendModelStatLike[];
}

/** 缓存命中率（0–1）；分母（新增输入 + 缓存写入 + 缓存命中）为 0 时没有意义，返回 null */
export function hitRateOf(stat: UsageTrendStatLike): number | null {
  const cacheable =
    stat.totalInputTokens +
    stat.totalCacheCreationTokens +
    stat.totalCacheReadTokens;
  return cacheable > 0 ? stat.totalCacheReadTokens / cacheable : null;
}

/**
 * 命中率 Y 轴的下限：命中率通常都在 90% 以上，从 0 画起柱子几乎一样高。
 * 取这批数据的最低值，往下再留半个「最低值到 100%」的距离（至少 2 个百分点）当余量，
 * 再向下取整到 5% 的整数档；上限固定 100%。没有数据、或算出来低于 50% 时从 0 画。Exported for unit tests.
 */
export function hitRateAxisFloor(rates: (number | null)[]): number {
  const known = rates.filter((rate): rate is number => rate != null);
  if (known.length === 0) return 0;
  const min = Math.min(...known);
  const padded = min - Math.max((1 - min) / 2, 0.02);
  // 加一点容差：0.95 * 20 在浮点下是 18.999…，直接取整会多掉一档
  const floor = Math.floor(padded * 20 + 1e-9) / 20;
  // 数据本身跨度很大（最低值远低于 50%）时截断已无意义，照常从 0 画
  return floor < 0.5 ? 0 : floor;
}

/** Build chart rows from backend trend stats. Exported for unit tests. */
export function buildUsageTrendChartData(
  trends: UsageTrendStatLike[] | undefined,
  options: {
    isHourly: boolean;
    dateLocale: string;
    /** Inclusive range endpoints (unix seconds). Used to decide year labels. */
    startDate: number;
    endDate: number;
  },
): UsageTrendChartPoint[] {
  const { isHourly, dateLocale, startDate, endDate } = options;
  const startYear = new Date(startDate * 1000).getFullYear();
  const endYear = new Date(endDate * 1000).getFullYear();
  const spansMultipleYears = startYear !== endYear;
  // 按小时时刻度只写钟点（日期在标题和时间范围里已经有）；跨天的范围在 0 点那格写日期，标出换日
  const spansMultipleDays =
    new Date(startDate * 1000).toDateString() !==
    new Date(endDate * 1000).toDateString();

  return (
    trends?.map((stat) => {
      const pointDate = new Date(stat.date);
      const cost = parseFiniteNumber(stat.totalCost);
      // Prefer a stable unique key from the source timestamp / date string.
      // Falling back to ISO keeps categories unique even if the backend
      // returns sparse points that share the same local MM/DD across years.
      const xKey = stat.date;
      const tooltipLabel = isHourly
        ? pointDate.toLocaleString(dateLocale, {
            year: "numeric",
            month: "2-digit",
            day: "2-digit",
            hour: "2-digit",
            minute: "2-digit",
          })
        : pointDate.toLocaleDateString(dateLocale, {
            year: "numeric",
            month: "2-digit",
            day: "2-digit",
          });
      const label = isHourly
        ? spansMultipleDays && pointDate.getHours() === 0
          ? pointDate.toLocaleDateString(dateLocale, {
              month: "2-digit",
              day: "2-digit",
            })
          : pointDate.toLocaleTimeString(dateLocale, {
              hour: "2-digit",
              minute: "2-digit",
              hourCycle: "h23",
            })
        : spansMultipleYears
          ? pointDate.toLocaleDateString(dateLocale, {
              year: "2-digit",
              month: "2-digit",
              day: "2-digit",
            })
          : pointDate.toLocaleDateString(dateLocale, {
              month: "2-digit",
              day: "2-digit",
            });

      return {
        xKey,
        rawDate: stat.date,
        label,
        tooltipLabel,
        hour: pointDate.getHours(),
        inputTokens: stat.totalInputTokens,
        outputTokens: stat.totalOutputTokens,
        cacheCreationTokens: stat.totalCacheCreationTokens,
        cacheReadTokens: stat.totalCacheReadTokens,
        requests: stat.requestCount ?? 0,
        tokens:
          stat.totalInputTokens +
          stat.totalOutputTokens +
          stat.totalCacheCreationTokens +
          stat.totalCacheReadTokens,
        cost: cost ?? null,
        hitRate: hitRateOf(stat),
        models: stat.models,
      };
    }) || []
  );
}

export interface UsageTrendModelSeries {
  /** Recharts 用的稳定 key（避免模型名里的点被当成字段路径） */
  key: string;
  /** null = 「其他 N 个模型」聚合序列 */
  model: string | null;
  count?: number;
  totalTokens: number;
  color: string;
}

/** 图表行 = 原始趋势点 + 每个模型序列当天的 token 数 */
export type UsageTrendChartRow = UsageTrendChartPoint & {
  modelValues: Record<string, number>;
};

/**
 * 按整个时间范围的总 token 把模型排成固定顺序：前 limit-1 个模型各一条序列，
 * 其余聚合成一条「其他」。柱状图用它做堆叠段，面积图用它加模型曲线。
 */
export function buildUsageTrendModelSeries(
  chartData: UsageTrendChartPoint[],
  limit: number = USAGE_TREND_MAX_MODEL_ROWS,
): UsageTrendModelSeries[] {
  const totals = new Map<string, number>();
  for (const point of chartData) {
    for (const entry of point.models ?? []) {
      totals.set(
        entry.model,
        (totals.get(entry.model) ?? 0) + entry.totalTokens,
      );
    }
  }
  if (totals.size === 0) return [];

  const sorted = [...totals.entries()].sort((a, b) => b[1] - a[1]);
  const cap = Math.max(1, limit);
  const visible = sorted.length > cap ? sorted.slice(0, cap - 1) : sorted;
  const series: UsageTrendModelSeries[] = visible.map(
    ([model, totalTokens], index) => ({
      key: `model-${index}`,
      model,
      totalTokens,
      color: USAGE_TREND_MODEL_COLORS[index % USAGE_TREND_MODEL_COLORS.length],
    }),
  );
  if (sorted.length > cap) {
    const rest = sorted.slice(cap - 1);
    series.push({
      key: "model-other",
      model: null,
      count: rest.length,
      totalTokens: rest.reduce((sum, [, value]) => sum + value, 0),
      color: USAGE_TREND_OTHER_MODEL_COLOR,
    });
  }
  return series;
}

/** 给每个图表行补上模型序列对应的 token 数，供 Recharts 的 dataKey 函数读取。 */
export function attachUsageTrendModelValues(
  chartData: UsageTrendChartPoint[],
  series: UsageTrendModelSeries[],
): UsageTrendChartRow[] {
  const keyByModel = new Map<string, string>();
  let otherKey: string | undefined;
  for (const entry of series) {
    if (entry.model == null) {
      otherKey = entry.key;
    } else {
      keyByModel.set(entry.model, entry.key);
    }
  }

  return chartData.map((point) => {
    const modelValues: Record<string, number> = {};
    for (const entry of series) modelValues[entry.key] = 0;
    for (const entry of point.models ?? []) {
      const key = keyByModel.get(entry.model) ?? otherKey;
      if (key != null) {
        modelValues[key] = (modelValues[key] ?? 0) + entry.totalTokens;
      }
    }
    return { ...point, modelValues };
  });
}

/** Resolve a tick label by the unique category key (not by filtered tick index). */
export function formatUsageTrendTickLabel(
  xKey: string,
  chartData: UsageTrendChartPoint[],
): string {
  const point = chartData.find((row) => row.xKey === xKey);
  return point?.label ?? xKey;
}

export interface UsageTrendTokenTickFormatter {
  format(value: number): string;
}

/**
 * 中日文的「万」「亿」各管四位数，5000万、2000亿 比英文的 50M、200B 宽一截，
 * 会把纵轴撑宽；这两段改写成 5千万、2千亿。
 */
function cjkThousandUnits(locale: string): Array<[number, string]> | null {
  if (locale === "zh-TW") {
    return [
      [1e11, "千億"],
      [1e7, "千萬"],
    ];
  }
  if (locale === "zh" || locale.startsWith("zh-")) {
    return [
      [1e11, "千亿"],
      [1e7, "千万"],
    ];
  }
  if (locale === "ja" || locale.startsWith("ja-")) {
    return [
      [1e11, "千億"],
      [1e7, "千万"],
    ];
  }
  return null;
}

export function createUsageTrendTokenTickFormatter(
  locale: string,
  unit?: TokenUnit,
): UsageTrendTokenTickFormatter {
  // 用量设置里选过单位制就按它画：国际缩写（50M / 2B）或中文数位（5千万 / 2千亿）。
  // 没传时保持按语言判定的上游行为（中文语言 → 万/亿，其余 → K/M/B）。
  if (unit === "intl") {
    const latin = new Intl.NumberFormat("en-US", {
      notation: "compact",
      compactDisplay: "short",
      maximumFractionDigits: 1,
    });
    return { format: (value: number) => latin.format(value) };
  }
  if (unit === "zh") {
    const isHant = locale.startsWith("zh-TW");
    const zhUnits = cjkThousandUnits(isHant ? "zh-TW" : "zh");
    const plain = new Intl.NumberFormat(isHant ? "zh-TW" : "zh-CN", {
      maximumFractionDigits: 1,
    });
    // 中文数位：千 / 万 / 亿，四位一级，和表格里的 formatTokenCount 同一口径
    const table: Array<[number, string]> = isHant
      ? [
          [1e8, "億"],
          [1e4, "萬"],
          [1e3, "千"],
        ]
      : [
          [1e8, "亿"],
          [1e4, "万"],
          [1e3, "千"],
        ];
    return {
      format(value: number) {
        const abs = Math.abs(value);
        const sign = value < 0 ? "-" : "";
        for (const [size, suffix] of table) {
          if (abs < size) continue;
          if (zhUnits) {
            for (const [big, bigUnit] of zhUnits) {
              if (abs < big || abs >= big * 10) continue;
              const scaledBig = Number((abs / big).toFixed(1));
              if (scaledBig < 10) {
                return sign + plain.format(scaledBig) + bigUnit;
              }
            }
          }
          const scaled = Number((abs / size).toPrecision(3));
          return sign + plain.format(scaled) + suffix;
        }
        return sign + plain.format(Math.round(abs));
      },
    };
  }
  // 不支持的语言统一退回英文，避免 Intl 隐式使用系统语言（例如中文单位）。
  locale = Intl.NumberFormat.supportedLocalesOf(locale)[0] ?? "en-US";
  const compact = new Intl.NumberFormat(locale, {
    notation: "compact",
    compactDisplay: "short",
    maximumFractionDigits: 1,
  });
  const units = cjkThousandUnits(locale);
  if (!units) return compact;
  const plain = new Intl.NumberFormat(locale, { maximumFractionDigits: 1 });
  return {
    format(value) {
      const abs = Math.abs(value);
      for (const [size, unit] of units) {
        if (abs < size || abs >= size * 10) continue;
        const scaled = Number((value / size).toFixed(1));
        // 9.96 千万这类进位到 10 的，交回原格式（9960万）
        if (Math.abs(scaled) < 10) return `${plain.format(scaled)}${unit}`;
      }
      return compact.format(value);
    },
  };
}

export function formatUsageTrendTokenTickLabel(
  value: unknown,
  formatter: UsageTrendTokenTickFormatter,
): string {
  const num = parseFiniteNumber(value);
  if (num == null) return "--";

  return formatter.format(num);
}

const AXIS_TICK = { fill: "var(--text-3)", fontSize: 11 };

/**
 * 量容器宽度给图表用，不用 Recharts 的 ResponsiveContainer / responsive：它们在 ResizeObserver 回调里排一次异步渲染，
 * 侧栏开合时图表会按旧宽度多画一帧，右边缘先错位再跳回来。ResizeObserver 回调在绘制前执行，
 * 这里用 flushSync 当场按新宽度重画，屏幕上第一帧就是对的。
 *
 * 量不到宽度（jsdom 之类没有布局的环境）时退回一个固定宽度，坐标轴刻度照样能渲染。
 */
function useContainerWidth<T extends HTMLElement = HTMLDivElement>() {
  const ref = useRef<T>(null);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    // 向下取整：SVG 用整数像素宽度，不能比实际容器多出半像素而被裁边。
    const measure = (value: number) =>
      Number.isFinite(value) ? Math.max(0, Math.floor(value)) : 0;
    setWidth(measure(el.getBoundingClientRect().width));
    const observer = new ResizeObserver(([entry]) => {
      const next = measure(entry.contentRect.width);
      flushSync(() => setWidth(next));
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  return [ref, width] as const;
}

/** 量不到宽度时按这个画：和卡片里图表的默认宽度一致 */
const FALLBACK_CHART_WIDTH = 640;

/** 入场动画的节奏；柱子的时长与 index.css 的 usage-trend-bar-rise 保持一致。 */
const BAR_ANIMATION_DURATION_MS = 420;
const BAR_ANIMATION_MAX_STAGGER_MS = 840;
const CURVE_ANIMATION_DURATION_MS = 900;
const CURVE_ANIMATION_STAGGER_MS = 70;
const PIE_ANIMATION_DURATION_MS = 1000;

/** 每根柱错开一点，但最多把整组入场控制在 840ms 的错峰范围内。 */
export function getUsageBarAnimationDelayMs(
  index: number,
  barCount: number,
): number {
  const safeIndex = Math.max(0, Math.floor(index));
  const safeCount = Math.max(1, Math.floor(barCount));
  const stagger =
    safeCount <= 1
      ? 0
      : Math.min(
          60,
          Math.max(12, BAR_ANIMATION_MAX_STAGGER_MS / (safeCount - 1)),
        );
  return Math.round(safeIndex * stagger);
}

/**
 * 尊重系统的「减少动态效果」。不支持 matchMedia 的非浏览器环境（如 jsdom）
 * 默认直接展示最终图形，动画用例会显式模拟 no-preference。
 */
function usePrefersReducedMotion() {
  const [reduced, setReduced] = useState(() => {
    if (
      typeof window === "undefined" ||
      typeof window.matchMedia !== "function"
    ) {
      return true;
    }
    return (
      window.matchMedia("(prefers-reduced-motion: reduce)")?.matches ?? true
    );
  });
  useEffect(() => {
    if (
      typeof window === "undefined" ||
      typeof window.matchMedia !== "function"
    ) {
      return;
    }
    const media = window.matchMedia("(prefers-reduced-motion: reduce)");
    if (!media) return;
    const update = () => setReduced(media.matches);
    update();
    media.addEventListener?.("change", update);
    return () => media.removeEventListener?.("change", update);
  }, []);
  return reduced;
}

interface UsageTrendBarShapeProps {
  x?: number;
  y?: number;
  width?: number;
  height?: number;
  fill?: string;
  radius?: number | readonly number[];
  index?: number;
  /** 整根堆叠柱的基线；各模型色段都绕它缩放，合起来是一根从底部升起的柱。 */
  stackedBarStart?: number;
  payload?: unknown;
}

function roundedTopBarPath(
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
): string {
  const r = Math.max(0, Math.min(radius, width / 2, height / 2));
  if (r < 0.01) {
    return `M ${x},${y} H ${x + width} V ${y + height} H ${x} Z`;
  }
  return [
    `M ${x},${y + r}`,
    `A ${r},${r} 0 0 1 ${x + r},${y}`,
    `H ${x + width - r}`,
    `A ${r},${r} 0 0 1 ${x + width},${y + r}`,
    `V ${y + height}`,
    `H ${x} Z`,
  ].join(" ");
}

/**
 * Recharts 的柱形动画会让所有柱子同时生长；这里给同一根堆叠柱的各色段
 * 相同的从左到右延迟，并让所有色段共用柱底作为缩放原点，形成逐根升起。
 */
function AnimatedUsageTrendBar({
  barCount,
  animateEntrance,
  onEntrancePlayed,
  ...shape
}: UsageTrendBarShapeProps & {
  barCount: number;
  animateEntrance: boolean;
  onEntrancePlayed: () => void;
}) {
  // Recharts 会在数值变化时换掉柱子的 DOM 节点。入场资格只在节点首次挂载时读取：
  // 同一张图刷新出来的新节点直接显示最终高度，不继承旧节点的动画，也不会重新播放入场。
  const [playsEntrance] = useState(animateEntrance);
  // 宽度测量完成、第一根柱子真正挂载后才把本图的入场资格记为已使用。
  // 父组件首次 effect 早于 ResponsiveContainer 给出宽度，不能在那里提前记。
  useEffect(() => {
    if (playsEntrance) onEntrancePlayed();
  }, [onEntrancePlayed, playsEntrance]);
  const x = Number(shape.x);
  const y = Number(shape.y);
  const width = Number(shape.width);
  const height = Number(shape.height);
  if (
    ![x, y, width, height].every(Number.isFinite) ||
    width <= 0 ||
    height <= 0
  ) {
    return null;
  }
  const index = Number.isFinite(Number(shape.index))
    ? Math.max(0, Math.floor(Number(shape.index)))
    : 0;
  const baseline = Number.isFinite(Number(shape.stackedBarStart))
    ? Number(shape.stackedBarStart)
    : y + height;
  const delayMs = getUsageBarAnimationDelayMs(index, barCount);
  const rawRadius = Array.isArray(shape.radius)
    ? Number(shape.radius[0])
    : Number(shape.radius ?? 0);
  const radius = Number.isFinite(rawRadius) ? rawRadius : 0;
  const style: CSSProperties & Record<`--${string}`, string | number> = {
    "--usage-trend-bar-delay": `${delayMs}ms`,
    "--usage-trend-bar-duration": `${BAR_ANIMATION_DURATION_MS}ms`,
    transformBox: "view-box",
    transformOrigin: `${x + width / 2}px ${baseline}px`,
  };

  return (
    <path
      className="usage-trend-bar"
      data-entrance={playsEntrance ? "true" : undefined}
      data-testid="usage-trend-bar"
      data-animation-index={index}
      data-animation-delay={delayMs}
      data-stack-baseline={baseline}
      d={roundedTopBarPath(x, y, width, height, radius)}
      fill={shape.fill}
      style={style}
    />
  );
}

export interface UsageTrendPieStatLike {
  model: string;
  requestCount?: number;
  totalTokens?: number;
  totalCost?: string | number;
  /** 命中率饼图按缓存命中量分配扇区，同时保留每个模型自己的命中率供图例展示。 */
  cacheReadTokens?: number;
  cacheableInputTokens?: number;
}

export interface UsageTrendPieSlice {
  /** Recharts 的 Pie data 要求对象可索引；字段本身仍由下列强类型约束。 */
  [key: string]: unknown;
  key: string;
  /** null 表示尾部聚合的「其他 N 个模型」。 */
  model: string | null;
  count?: number;
  value: number;
  share: number;
  color: string;
  /** 仅命中率口径：该模型的缓存命中 ÷ 可缓存输入。 */
  hitRate?: number | null;
}

/**
 * 用区间内的模型统计生成饼图切片，值之和就是饼的 100%。
 * 请求/成本/真实消耗 Tokens 都是可加指标；命中率不可相加，因此按缓存命中 Tokens
 * 分配扇区，并在图例与悬停卡中附带各模型自己的命中率。
 */
export function buildUsageTrendPieSlices(
  stats: readonly UsageTrendPieStatLike[] | undefined,
  metric: UsageMetric,
  limit: number = USAGE_TREND_MAX_MODEL_ROWS,
): UsageTrendPieSlice[] {
  const positive = (value: unknown) => {
    const parsed = parseFiniteNumber(value);
    return parsed != null && parsed > 0 ? parsed : 0;
  };
  const entries = (stats ?? [])
    .map((stat) => {
      const cacheRead = positive(stat.cacheReadTokens);
      const cacheable = positive(stat.cacheableInputTokens);
      const value =
        metric === "tokens"
          ? positive(stat.totalTokens)
          : metric === "cost"
            ? positive(stat.totalCost)
            : metric === "requests"
              ? positive(stat.requestCount)
              : cacheRead;
      return {
        stat,
        value,
        cacheRead,
        cacheable,
        hitRate: cacheable > 0 ? cacheRead / cacheable : null,
      };
    })
    .filter((entry) => entry.value > 0)
    .sort(
      (a, b) => b.value - a.value || a.stat.model.localeCompare(b.stat.model),
    );
  if (entries.length === 0) return [];

  const total = entries.reduce((sum, entry) => sum + entry.value, 0);
  if (!(total > 0)) return [];
  const cap = Math.max(1, limit);
  const visible = entries.length > cap ? entries.slice(0, cap - 1) : entries;
  const slices: UsageTrendPieSlice[] = visible.map((entry, index) => ({
    key: `pie-model-${index}`,
    model: entry.stat.model,
    value: entry.value,
    share: entry.value / total,
    color: USAGE_TREND_MODEL_COLORS[index % USAGE_TREND_MODEL_COLORS.length],
    hitRate: metric === "hitRate" ? entry.hitRate : undefined,
  }));
  if (entries.length > cap) {
    const rest = entries.slice(cap - 1);
    const value = rest.reduce((sum, entry) => sum + entry.value, 0);
    const cacheRead = rest.reduce((sum, entry) => sum + entry.cacheRead, 0);
    const cacheable = rest.reduce((sum, entry) => sum + entry.cacheable, 0);
    slices.push({
      key: "pie-model-other",
      model: null,
      count: rest.length,
      value,
      share: value / total,
      color: USAGE_TREND_OTHER_MODEL_COLOR,
      hitRate:
        metric === "hitRate"
          ? cacheable > 0
            ? cacheRead / cacheable
            : null
          : undefined,
    });
  }
  return slices;
}

interface TrendPieTooltipItem {
  payload?: UsageTrendPieSlice;
}

function TrendPieTooltip({
  active,
  payload,
  formatShare,
  formatValue,
  metricLabel,
}: {
  active?: boolean;
  payload?: ReadonlyArray<TrendPieTooltipItem>;
  formatShare: (share: number) => string;
  formatValue: (slice: UsageTrendPieSlice) => string;
  metricLabel: string;
}) {
  const { t } = useTranslation();
  const slice = active ? payload?.[0]?.payload : undefined;
  if (!slice) return null;
  return (
    <div className="rounded-[8px] border border-border bg-surface px-3 py-2 text-caption text-fg-1 shadow-v7-md">
      <div className="mb-1 flex items-center gap-2 font-semibold">
        <span
          aria-hidden="true"
          className="h-2 w-2 shrink-0 rounded-[2px]"
          style={{ background: slice.color }}
        />
        <span className="max-w-[220px] truncate">
          {slice.model ??
            t("usage.trend.moreModels", {
              count: slice.count ?? 0,
              defaultValue: `其他 ${slice.count ?? 0} 个模型`,
            })}
        </span>
      </div>
      <div className="flex items-center gap-3 tabular-nums">
        <span className="text-fg-2">{formatShare(slice.share)}</span>
        <span className="text-fg-2">{metricLabel}</span>
        <span className="ms-auto ps-3">{formatValue(slice)}</span>
      </div>
    </div>
  );
}

const PIE_CHART_SIZE = { width: 152, height: 132 } as const;
/** 模型图例固定两列并按列优先填充：4 项为 1 3 / 2 4，8 项为 1 5 / 2 6 / 3 7 / 4 8。 */
export function getPieLegendLayout(itemCount: number) {
  const count = Math.max(0, Math.floor(itemCount));
  if (count === 0) return { rows: 1, columns: 1 };
  const columns = Math.min(2, count);
  return { rows: Math.ceil(count / columns), columns };
}

/** 饼图只读取区间内的模型汇总，不发送时间粒度，也不依赖趋势桶。 */
function UsageTrendPie({
  range,
  metric,
  appType,
  providerName,
  model,
  refreshIntervalMs,
  metricLabel,
}: {
  range: UsageRangeSelection;
  metric: UsageMetric;
  appType?: string;
  providerName?: string;
  model?: string;
  refreshIntervalMs: number;
  metricLabel: string;
}) {
  const { t, i18n } = useTranslation();
  const prefersReducedMotion = usePrefersReducedMotion();
  const { money } = useMoneyFormat();
  const { tokensShort } = useTokenFormat();
  const language = i18n.resolvedLanguage || i18n.language || "en";
  const dateLocale = getLocaleFromLanguage(language);
  const {
    data: stats,
    isLoading,
    isPlaceholderData,
  } = useModelStats(
    range,
    { appType, providerName, model },
    {
      enabled: true,
      refetchInterval: refreshIntervalMs > 0 ? refreshIntervalMs : false,
    },
  );
  const slices = useMemo(
    () => buildUsageTrendPieSlices(stats, metric),
    [stats, metric],
  );
  const percent = useMemo(
    () =>
      new Intl.NumberFormat(dateLocale, {
        style: "percent",
        maximumFractionDigits: 1,
      }),
    [dateLocale],
  );
  const formatShare = (share: number) => percent.format(share);
  const formatValue = (slice: UsageTrendPieSlice) => {
    if (metric === "tokens") return tokensShort(slice.value, language);
    if (metric === "cost") return money(slice.value, 4);
    if (metric === "requests") return fmtInt(slice.value, dateLocale);
    return slice.hitRate == null ? "—" : formatHitRatePercent(slice.hitRate);
  };
  const total = slices.reduce((sum, slice) => sum + slice.value, 0);
  const overallHitRate = useMemo(() => {
    if (metric !== "hitRate") return null;
    let cacheRead = 0;
    let cacheable = 0;
    for (const stat of stats ?? []) {
      const read = parseFiniteNumber(stat.cacheReadTokens);
      const input = parseFiniteNumber(stat.cacheableInputTokens);
      if (read != null && read > 0) cacheRead += read;
      if (input != null && input > 0) cacheable += input;
    }
    return cacheable > 0 ? cacheRead / cacheable : null;
  }, [stats, metric]);
  const totalLabel =
    metric === "hitRate"
      ? overallHitRate == null
        ? "—"
        : formatHitRatePercent(overallHitRate)
      : formatValue({
          key: "total",
          model: null,
          value: total,
          share: 1,
          color: "var(--chart-usage)",
        });
  // 只随筛选变化重播，不因同区间内的实时数值刷新而反复转圈。
  const pieAnimationKey = [
    range.preset,
    range.customStartDate ?? "",
    range.customEndDate ?? "",
    range.liveEndTime ? 1 : 0,
    metric,
    appType ?? "",
    providerName ?? "",
    model ?? "",
    slices.length,
  ].join("|");

  // 时间范围/筛选切换时 useModelStats 会用 keepPreviousData 暂留上一批数据；
  // 这里必须按加载态处理，不能先把上一时间范围的饼图和旧占比动画播一遍。
  if (isLoading || isPlaceholderData) {
    return (
      <div
        data-testid="usage-trend-pie-loading"
        className="flex h-[132px] items-center justify-center"
      >
        <Loader2 className="h-5 w-5 animate-spin text-fg-3" />
      </div>
    );
  }
  if (slices.length === 0) {
    return (
      <div className="flex h-[132px] items-center justify-center text-caption text-fg-3">
        {t("usage.noData")}
      </div>
    );
  }

  const legendLayout = getPieLegendLayout(slices.length);

  return (
    <div
      data-testid="usage-trend-pie"
      className="mt-1 flex h-[132px] w-full min-w-0 max-w-full items-center gap-3"
    >
      <div
        className="relative h-[132px] w-[152px] shrink-0"
        aria-label={t("usage.trend.titlePie", {
          metric: metricLabel,
          defaultValue: "{{metric}} · 模型占比",
        })}
        role="img"
      >
        <PieChart width={PIE_CHART_SIZE.width} height={PIE_CHART_SIZE.height}>
          <Pie
            key={pieAnimationKey}
            data={slices}
            dataKey="value"
            nameKey="model"
            cx={76}
            cy={66}
            innerRadius={38}
            outerRadius={59}
            paddingAngle={slices.length > 1 ? 1.5 : 0}
            stroke="none"
            // Recharts 的角度增大方向是逆时针；从 12 点往负角展开才是顺时针。
            startAngle={90}
            endAngle={-270}
            isAnimationActive={!prefersReducedMotion}
            animationBegin={0}
            animationDuration={PIE_ANIMATION_DURATION_MS}
            animationEasing="ease-out"
          >
            {slices.map((slice) => (
              <Cell key={slice.key} fill={slice.color} />
            ))}
          </Pie>
          <Tooltip
            content={
              <TrendPieTooltip
                formatShare={formatShare}
                formatValue={formatValue}
                metricLabel={metricLabel}
              />
            }
          />
        </PieChart>
        <div className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center px-8 text-center">
          <span className="max-w-full truncate text-[10px] leading-4 text-fg-3">
            {metricLabel}
          </span>
          <span className="max-w-full truncate text-body font-semibold leading-5 tabular-nums text-fg-1">
            {totalLabel}
          </span>
        </div>
      </div>
      <ul
        data-testid="usage-trend-pie-legend"
        aria-label={metricLabel}
        className="m-0 grid min-w-0 flex-1 list-none grid-flow-col content-start gap-x-4 gap-y-1 p-0 pe-1 text-caption"
        style={{
          gridTemplateRows: `repeat(${legendLayout.rows}, minmax(0, auto))`,
          gridTemplateColumns: `repeat(${legendLayout.columns}, minmax(0, 1fr))`,
        }}
      >
        {slices.map((slice) => {
          const name =
            slice.model ??
            t("usage.trend.moreModels", {
              count: slice.count ?? 0,
              defaultValue: `其他 ${slice.count ?? 0} 个模型`,
            });
          const shareLabel = formatShare(slice.share);
          const valueLabel = formatValue(slice);
          return (
            <li
              key={slice.key}
              className="flex min-w-0 items-center gap-1.5 whitespace-nowrap tabular-nums"
              title={`${name} ${shareLabel} (${valueLabel})`}
            >
              <span
                aria-hidden="true"
                className="h-2.5 w-2.5 shrink-0 rounded-[2px]"
                style={{ background: slice.color }}
              />
              <span className="min-w-0 truncate text-fg-2">{name}</span>{" "}
              <span className="shrink-0">
                <span className="font-medium text-fg-1">{shareLabel}</span>{" "}
                <span className="ms-1 text-fg-3">({valueLabel})</span>
              </span>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/**
 * Recharts 注入的 tooltip 载荷：我们只关心第一项的原始图表行。
 * 声明成结构而非 recharts 内部类型，免得为一处 hover 引入它的私有形状。
 */
interface TrendTooltipPayloadItem {
  payload?: UsageTrendChartRow;
  value?: unknown;
}

interface TrendTooltipBoxProps {
  active?: boolean;
  payload?: ReadonlyArray<TrendTooltipPayloadItem>;
  metric: UsageMetric;
  /** 有模型筛选时不显示模型区 */
  selectedModel?: string;
  hasCacheCreation: boolean;
  modelColors: Record<string, string>;
  dateLocale: string;
  metricLabel: string;
  formatMetric: (value: unknown) => string;
}

/** tokens 指标走带模型拆分的 tooltip，其它指标只画一行数值。 */
function TrendTooltipBox({
  active,
  payload,
  metric,
  selectedModel,
  hasCacheCreation,
  modelColors,
  dateLocale,
  metricLabel,
  formatMetric,
}: TrendTooltipBoxProps) {
  const first = payload?.[0];
  const point = first?.payload;
  if (!active || payload == null || payload.length === 0) return null;

  if (metric === "tokens") {
    return (
      <UsageTrendTooltip
        point={point}
        hasCacheCreation={hasCacheCreation}
        showModels={!selectedModel && !!point?.models?.length}
        modelColors={modelColors}
        locale={dateLocale}
      />
    );
  }

  const heading = point?.tooltipLabel ?? point?.label ?? "";
  return (
    <div className="rounded-[8px] border border-border bg-surface px-3 py-2 text-caption text-fg-1 shadow-v7-md">
      <p className="mb-1 font-semibold">{heading}</p>
      <div className="flex items-center gap-2 tabular-nums">
        <span
          aria-hidden="true"
          className="h-2 w-2 rounded-[2px] bg-chart-usage"
        />
        <span className="text-fg-2">{metricLabel}</span>
        <span className="ms-auto ps-3">
          {formatMetric(point ? point[metric] : first?.value)}
        </span>
      </div>
    </div>
  );
}

export function UsageTrendChart({
  range,
  metric,
  appType,
  providerName,
  model,
  granularity,
  refreshIntervalMs,
  embedded = false,
  chartType: chartTypeOverride,
}: UsageTrendChartProps) {
  const { t, i18n } = useTranslation();
  const { money, moneyTick, rate } = useMoneyFormat();
  // 用量页筛选栏可直接切换；未传入时沿用「设置」里保存的样式。
  // 设置是异步加载的，半截打开时先按默认值，旧的值到齐再切换。
  const { data: settings } = useSettingsQuery();
  const chartType =
    chartTypeOverride ?? resolveTrendChartType(settings?.usageDisplay);
  const isPie = chartType === "pie";
  // Token 单位制跟用量设置走（国际 K/M/B ↔ 中文 千/万/亿）
  const { tokenUnit } = useTokenFormat();
  const prefersReducedMotion = usePrefersReducedMotion();
  const { startDate, endDate } = resolveUsageRange(range);
  const { data: trends, isLoading } = useUsageTrends(
    range,
    { appType, providerName, model },
    {
      // 饼图用区间模型汇总，不请求按时间分桶；也不把时间粒度带进查询键。
      granularity: isPie ? undefined : granularity,
      enabled: !isPie,
      refetchInterval: refreshIntervalMs > 0 ? refreshIntervalMs : false,
    },
  );

  const durationSeconds = Math.max(endDate - startDate, 0);
  // 有明确粒度时按粒度决定标签形式；没给（热力图抽屉）就沿用跨度为尺的旧行为
  const isHourly = granularity
    ? isSubDayUsageGranularity(granularity)
    : durationSeconds <= 24 * 60 * 60;
  const language = i18n.resolvedLanguage || i18n.language || "en";
  const dateLocale = getLocaleFromLanguage(language);
  const tokenTickFormatter = useMemo(
    () => createUsageTrendTokenTickFormatter(dateLocale, tokenUnit),
    [dateLocale, tokenUnit],
  );

  const chartData = useMemo(
    () =>
      buildUsageTrendChartData(trends, {
        isHourly,
        dateLocale,
        startDate,
        endDate,
      }),
    [trends, isHourly, dateLocale, startDate, endDate],
  );

  // 全部模型的 token 趋势：柱状图按模型堆叠，面积图只画各模型曲线。
  // 不再叠一条总量面积：最大值模型本就会与总量重合，容易看成「输入/输出」两类。
  const modelSeries = useMemo(
    () =>
      metric === "tokens" && !model
        ? buildUsageTrendModelSeries(chartData)
        : [],
    [metric, model, chartData],
  );
  const chartRows = useMemo(
    () => attachUsageTrendModelValues(chartData, modelSeries),
    [chartData, modelSeries],
  );
  const modelColors = useMemo(() => {
    const colors: Record<string, string> = {};
    for (const entry of modelSeries) {
      if (entry.model != null) colors[entry.model] = entry.color;
    }
    return colors;
  }, [modelSeries]);
  const hasCacheCreation =
    metric === "tokens" &&
    chartData.some((point) => point.cacheCreationTokens !== 0);
  // 仅在筛选、指标、图表类型或时间分桶变化时重播；同区间内实时到账的数据不重播。
  // 系列数可能随一次刷新增减，不能拿它当动画身份，否则整张图会被换掉重播。
  const chartAnimationKey = [
    chartType,
    metric,
    granularity ?? "",
    range.preset,
    range.customStartDate ?? "",
    range.customEndDate ?? "",
    range.liveEndTime ? 1 : 0,
    appType ?? "",
    providerName ?? "",
    model ?? "",
  ].join("|");
  // 第一根柱子挂载后记下这张图的身份。后续刷新只让新挂载的柱子拿到 false；
  // 已经挂载的柱子保留挂载时读到的资格，正在播的入场动画不会被中途撤掉。
  const entrancePlayedKeyRef = useRef<string | null>(null);
  const animateEntrance = entrancePlayedKeyRef.current !== chartAnimationKey;
  const markEntrancePlayed = useCallback(() => {
    entrancePlayedKeyRef.current = chartAnimationKey;
  }, [chartAnimationKey]);
  const renderUsageBarShape = useCallback(
    (shapeProps: unknown) => (
      <AnimatedUsageTrendBar
        {...(shapeProps as UsageTrendBarShapeProps)}
        barCount={chartRows.length}
        animateEntrance={animateEntrance}
        onEntrancePlayed={markEntrancePlayed}
      />
    ),
    [chartRows.length, animateEntrance, markEntrancePlayed],
  );

  // 单指标：图只画指标条选中的那一个，单 Y 轴，标题和 tooltip 跟着走。
  const metricLabel = {
    cost: t("usage.trend.cost"),
    requests: t("usage.trend.requestsLegend"),
    tokens: t("usage.trend.tokens"),
    hitRate: t("usage.cacheHitRate"),
  }[metric];

  const formatMetric = (value: unknown) => {
    if (metric === "cost") return money(value, 4);
    if (metric === "hitRate") {
      const hitRate = parseFiniteNumber(value);
      return hitRate == null ? "—" : formatHitRatePercent(hitRate);
    }
    return fmtInt(value, dateLocale);
  };
  const formatYTick = (value: unknown) => {
    if (metric === "cost") return moneyTick(value);
    // 下限常是 95% 这类，中间刻度会落在 97.5%，留一位小数
    if (metric === "hitRate")
      return `${+((Number(value) || 0) * 100).toFixed(1)}%`;
    return formatUsageTrendTokenTickLabel(value, tokenTickFormatter);
  };

  const hitRateFloor = useMemo(
    () => hitRateAxisFloor(chartData.map((point) => point.hitRate)),
    [chartData],
  );

  const Chart = chartType === "bar" ? BarChart : AreaChart;
  const [chartBoxRef, chartWidth] = useContainerWidth();
  // 成本先换算成显示币种再画，Y 轴才会按这个币种挑整齐的刻度。
  const dataKey =
    metric === "cost"
      ? (point: UsageTrendChartPoint) =>
          point.cost == null ? null : point.cost * rate
      : metric;

  const titleId = embedded ? "usage-heatmap-trend-title" : "usage-trend-title";
  const granularityLabel = granularity
    ? t(`usage.granularity.${granularity}`, {
        defaultValue: USAGE_GRANULARITY_LABELS[granularity],
      })
    : isHourly
      ? t("usage.trend.hourly")
      : t("usage.trend.daily");

  return (
    <section
      aria-labelledby={titleId}
      className={`min-w-0 max-w-full ${embedded ? "pt-2" : "px-4 pb-2.5 pt-5"}`}
    >
      <h2
        id={titleId}
        className="m-0 min-h-7 whitespace-nowrap text-caption font-semibold leading-7 text-fg-2"
      >
        {isPie
          ? t("usage.trend.titlePie", {
              metric: metricLabel,
              defaultValue: "{{metric}} · 模型占比",
            })
          : t("usage.trend.titleMetric", {
              metric: metricLabel,
              granularity: granularityLabel,
            })}
      </h2>

      {!isPie && modelSeries.length > 0 && (
        <div
          data-testid="usage-trend-model-legend"
          className="flex flex-wrap items-center gap-x-3 gap-y-1 text-caption text-fg-2"
        >
          <span className="text-fg-3">
            {t("usage.trend.modelSection", { defaultValue: "模型" })}
          </span>
          {modelSeries.map((series) => (
            <span
              key={series.key}
              className="inline-flex items-center gap-1 whitespace-nowrap"
            >
              <span
                aria-hidden="true"
                className="h-2.5 w-2.5 shrink-0 rounded-[2px]"
                style={{ background: series.color }}
              />
              {series.model ??
                t("usage.trend.moreModels", {
                  count: series.count ?? 0,
                  defaultValue: `其他 ${series.count ?? 0} 个模型`,
                })}
            </span>
          ))}
        </div>
      )}

      {isPie ? (
        <UsageTrendPie
          range={range}
          metric={metric}
          appType={appType}
          providerName={providerName}
          model={model}
          refreshIntervalMs={refreshIntervalMs}
          metricLabel={metricLabel}
        />
      ) : (
        <div
          ref={chartBoxRef}
          className="mt-1 h-[132px] w-full min-w-0 max-w-full"
        >
          {isLoading ? (
            <div className="flex h-full items-center justify-center">
              <Loader2 className="h-5 w-5 animate-spin text-fg-3" />
            </div>
          ) : (
            <Chart
              key={chartAnimationKey}
              width={chartWidth || FALLBACK_CHART_WIDTH}
              height={132}
              data={chartRows}
              margin={{ top: 6, right: 0, left: 0, bottom: 0 }}
            >
              <CartesianGrid
                vertical={false}
                stroke="var(--chart-grid)"
                strokeWidth={1}
              />
              {/* 🔴 分类键必须是后端 RFC3339 桶时间戳（xKey），不能用显示文字，否则跨年错位 */}
              <XAxis
                dataKey="xKey"
                axisLine={false}
                tickLine={false}
                tick={AXIS_TICK}
                tickMargin={6}
                minTickGap={12}
                tickFormatter={(value) =>
                  formatUsageTrendTickLabel(String(value), chartRows)
                }
                allowDuplicatedCategory={false}
              />
              <YAxis
                width="auto"
                axisLine={false}
                tickLine={false}
                tick={AXIS_TICK}
                tickCount={3}
                domain={metric === "hitRate" ? [hitRateFloor, 1] : undefined}
                tickFormatter={formatYTick}
              />
              <Tooltip
                content={
                  <TrendTooltipBox
                    metric={metric}
                    selectedModel={model}
                    hasCacheCreation={hasCacheCreation}
                    modelColors={modelColors}
                    dateLocale={dateLocale}
                    metricLabel={metricLabel}
                    formatMetric={formatMetric}
                  />
                }
                cursor={
                  chartType === "bar"
                    ? { fill: "var(--bg-subtle)" }
                    : { stroke: "var(--text-3)", strokeDasharray: "3 3" }
                }
              />
              {metric === "tokens" ? (
                chartType === "bar" ? (
                  // 每个时间桶一根柱：柱内按「模型」的 token 总量多段堆叠，
                  // 不再按 token 类型拆段，也绝不能并排多根柱。
                  modelSeries.length > 0 ? (
                    modelSeries.map((series, index) => (
                      <Bar
                        key={series.key}
                        dataKey={(row: UsageTrendChartRow) =>
                          row.modelValues?.[series.key] ?? 0
                        }
                        name={
                          series.model ??
                          t("usage.trend.moreModels", {
                            count: series.count ?? 0,
                            defaultValue: `其他 ${series.count ?? 0} 个模型`,
                          })
                        }
                        stackId="model-tokens"
                        fill={series.color}
                        radius={
                          index === modelSeries.length - 1
                            ? [3, 3, 0, 0]
                            : undefined
                        }
                        maxBarSize={36}
                        shape={renderUsageBarShape}
                        isAnimationActive={false}
                      />
                    ))
                  ) : (
                    // 单个模型（或后端没有模型拆分数据）时，柱子只表达这个
                    // 模型/总量的 token，不再拆 token 类型。
                    <Bar
                      dataKey="tokens"
                      name={model ?? metricLabel}
                      fill={
                        model ? getModelTrendColor(model) : "var(--chart-usage)"
                      }
                      radius={[3, 3, 0, 0]}
                      maxBarSize={36}
                      shape={renderUsageBarShape}
                      isAnimationActive={false}
                    />
                  )
                ) : modelSeries.length > 0 ? (
                  // 全部模型：每个模型一条自己的彩色曲线，颜色与图例、悬停明细一致。
                  // 不把总量面积压在后面，否则最大的模型与总量重合，会被误读成两类 token。
                  modelSeries.map((series, index) => (
                    <Area
                      key={series.key}
                      className="usage-trend-model-curve"
                      data-testid="usage-trend-model-curve"
                      type="monotone"
                      dataKey={(row: UsageTrendChartRow) =>
                        row.modelValues?.[series.key] ?? 0
                      }
                      name={
                        series.model ??
                        t("usage.trend.moreModels", {
                          count: series.count ?? 0,
                          defaultValue: `其他 ${series.count ?? 0} 个模型`,
                        })
                      }
                      stroke={series.color}
                      strokeWidth={2}
                      fill={series.color}
                      fillOpacity={0.06}
                      dot={
                        chartRows.length === 1
                          ? { r: 3, fill: series.color, stroke: series.color }
                          : false
                      }
                      activeDot={{
                        r: 4,
                        fill: series.color,
                        stroke: series.color,
                      }}
                      isAnimationActive={!prefersReducedMotion}
                      animationBegin={
                        prefersReducedMotion
                          ? 0
                          : index * CURVE_ANIMATION_STAGGER_MS
                      }
                      animationDuration={CURVE_ANIMATION_DURATION_MS}
                      animationEasing="ease-out"
                    />
                  ))
                ) : (
                  // 单个模型（或后端暂无模型拆分）只画当前这一条，沿用模型颜色。
                  <Area
                    type="monotone"
                    dataKey="tokens"
                    name={model ?? metricLabel}
                    stroke={
                      model ? getModelTrendColor(model) : "var(--chart-usage)"
                    }
                    strokeWidth={2}
                    fill={
                      model ? getModelTrendColor(model) : "var(--chart-usage)"
                    }
                    fillOpacity={0.16}
                    dot={
                      chartRows.length === 1
                        ? {
                            r: 3,
                            fill: model
                              ? getModelTrendColor(model)
                              : "var(--chart-usage)",
                            stroke: model
                              ? getModelTrendColor(model)
                              : "var(--chart-usage)",
                          }
                        : false
                    }
                    activeDot={{
                      r: 4,
                      fill: model
                        ? getModelTrendColor(model)
                        : "var(--chart-usage)",
                    }}
                    isAnimationActive={!prefersReducedMotion}
                    animationBegin={0}
                    animationDuration={CURVE_ANIMATION_DURATION_MS}
                    animationEasing="ease-out"
                  />
                )
              ) : chartType === "bar" ? (
                <Bar
                  dataKey={dataKey}
                  name={metricLabel}
                  fill="var(--chart-usage)"
                  radius={[3, 3, 0, 0]}
                  maxBarSize={36}
                  shape={renderUsageBarShape}
                  isAnimationActive={false}
                />
              ) : (
                <Area
                  type="monotone"
                  dataKey={dataKey}
                  name={metricLabel}
                  stroke="var(--chart-usage)"
                  strokeWidth={2}
                  fill="var(--chart-usage)"
                  fillOpacity={0.16}
                  dot={chartRows.length === 1 ? { r: 3 } : false}
                  activeDot={{ r: 4 }}
                  isAnimationActive={!prefersReducedMotion}
                  animationBegin={0}
                  animationDuration={CURVE_ANIMATION_DURATION_MS}
                  animationEasing="ease-out"
                />
              )}
            </Chart>
          )}
        </div>
      )}
    </section>
  );
}
