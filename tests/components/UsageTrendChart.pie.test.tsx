import type { ComponentProps } from "react";
import { screen } from "@testing-library/react";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  UsageTrendChart,
  buildUsageTrendPieSlices,
  getPieLegendLayout,
  type UsageTrendPieStatLike,
} from "@/components/usage/UsageTrendChart";

const usageMocks = vi.hoisted(() => ({
  trends: vi.fn(),
  models: vi.fn(),
}));

vi.mock("recharts", async (importOriginal) => {
  const recharts = await importOriginal<typeof import("recharts")>();
  return {
    ...recharts,
    ResponsiveContainer: (
      props: ComponentProps<typeof recharts.ResponsiveContainer>,
    ) => <recharts.ResponsiveContainer {...props} width={640} height={132} />,
  };
});

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: { metric?: string; defaultValue?: string }) =>
      options?.defaultValue
        ? options.metric
          ? options.defaultValue.replace("{{metric}}", options.metric)
          : options.defaultValue
        : key,
    i18n: { resolvedLanguage: "en", language: "en" },
  }),
}));

vi.mock("@/lib/query/usage", () => ({
  useUsageTrends: (...args: unknown[]) => usageMocks.trends(...args),
  useModelStats: (...args: unknown[]) => usageMocks.models(...args),
}));

const STATS: UsageTrendPieStatLike[] = [
  {
    model: "deepseek-v4.1-flash",
    requestCount: 20,
    totalTokens: 800,
    totalCost: "0.80",
    cacheReadTokens: 700,
    cacheableInputTokens: 800,
  },
  {
    model: "glm-5.3",
    requestCount: 60,
    totalTokens: 150,
    totalCost: "0.15",
    cacheReadTokens: 20,
    cacheableInputTokens: 100,
  },
  {
    model: "gemini-4-hydrogen",
    requestCount: 20,
    totalTokens: 50,
    totalCost: "0.05",
    cacheReadTokens: 10,
    cacheableInputTokens: 20,
  },
];

describe("getPieLegendLayout", () => {
  it("always uses at most two columns and balances their rows", () => {
    expect(getPieLegendLayout(0)).toEqual({ rows: 1, columns: 1 });
    expect(getPieLegendLayout(1)).toEqual({ rows: 1, columns: 1 });
    expect(getPieLegendLayout(2)).toEqual({ rows: 1, columns: 2 });
    expect(getPieLegendLayout(3)).toEqual({ rows: 2, columns: 2 });
    expect(getPieLegendLayout(4)).toEqual({ rows: 2, columns: 2 });
    expect(getPieLegendLayout(5)).toEqual({ rows: 3, columns: 2 });
    expect(getPieLegendLayout(8)).toEqual({ rows: 4, columns: 2 });
    expect(getPieLegendLayout(10)).toEqual({ rows: 5, columns: 2 });
  });
});

describe("buildUsageTrendPieSlices", () => {
  it.each([
    ["tokens", [800, 150, 50]],
    ["cost", [0.8, 0.15, 0.05]],
    ["requests", [60, 20, 20]],
    ["hitRate", [700, 20, 10]],
  ] as const)("aggregates positive model shares for %s", (metric, expected) => {
    const slices = buildUsageTrendPieSlices(STATS, metric);
    expect(slices.map((slice) => slice.value)).toEqual(expected);
    expect(slices.reduce((sum, slice) => sum + slice.share, 0)).toBeCloseTo(1);
  });

  it("keeps each model's own hit rate while shares use cache reads", () => {
    const slices = buildUsageTrendPieSlices(STATS, "hitRate");
    expect(slices.map((slice) => slice.hitRate)).toEqual([0.875, 0.2, 0.5]);
    expect(slices.map((slice) => slice.share)).toEqual([
      700 / 730,
      20 / 730,
      10 / 730,
    ]);
  });

  it("folds the tail into one colored other slice and ignores zero values", () => {
    const slices = buildUsageTrendPieSlices(
      [
        ...STATS,
        {
          model: "unused",
          totalTokens: 0,
          requestCount: 0,
          totalCost: "0",
          cacheReadTokens: 0,
        },
      ],
      "tokens",
      2,
    );
    expect(slices.map((slice) => slice.model)).toEqual([
      "deepseek-v4.1-flash",
      null,
    ]);
    expect(slices[1]).toMatchObject({ count: 2, value: 200 });
    expect(slices[1].color).not.toBe(slices[0].color);
    expect(buildUsageTrendPieSlices([], "tokens")).toEqual([]);
  });
});

describe("UsageTrendChart pie", () => {
  beforeEach(() => {
    usageMocks.trends
      .mockReset()
      .mockReturnValue({ data: [], isLoading: false });
    usageMocks.models
      .mockReset()
      .mockReturnValue({ data: STATS, isLoading: false });
    Element.prototype.getBoundingClientRect = vi.fn(
      () =>
        ({
          width: 640,
          height: 132,
          top: 0,
          left: 0,
          right: 640,
          bottom: 132,
          x: 0,
          y: 0,
          toJSON: () => ({}),
        }) as DOMRect,
    );
  });
  afterEach(() => vi.restoreAllMocks());

  it("renders a model-share pie from range aggregates, bypassing trend buckets and granularity", () => {
    const { container } = render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        chartType="pie"
        granularity="1h"
        refreshIntervalMs={0}
      />,
    );

    expect(screen.getByRole("heading").textContent).toContain("模型占比");
    expect(screen.getByTestId("usage-trend-pie")).toBeInTheDocument();
    expect(screen.queryByTestId("usage-trend-model-legend")).toBeNull();
    expect(container.querySelectorAll(".recharts-pie-sector")).toHaveLength(3);
    const fills = [
      ...container.querySelectorAll(".recharts-pie-sector path"),
    ].map((path) => path.getAttribute("fill"));
    expect(new Set(fills).size).toBe(3);

    const legend = screen.getByTestId("usage-trend-pie-legend");
    expect(legend.textContent).toContain("deepseek-v4.1-flash");
    expect(legend.textContent).toContain("glm-5.3");
    expect(legend.textContent).toContain("gemini-4-hydrogen");
    expect(legend.textContent).toContain("80%");
    const rows = [...legend.querySelectorAll("li")];
    expect(rows.map((row) => row.textContent)).toEqual([
      "deepseek-v4.1-flash 80% (800)",
      "glm-5.3 15% (150)",
      "gemini-4-hydrogen 5% (50)",
    ]);
    expect(rows.map((row) => row.getAttribute("title"))).toEqual(
      rows.map((row) => row.textContent),
    );
    expect(legend).toHaveClass("grid-flow-col");
    expect(legend.style.gridTemplateRows).toBe("repeat(2, minmax(0, auto))");
    expect(legend.style.gridTemplateColumns).toBe("repeat(2, minmax(0, 1fr))");
    expect(legend.querySelector("li > span:last-child")?.textContent).toBe(
      "80% (800)",
    );
    expect(
      legend.querySelector("li > span:last-child > span:last-child"),
    ).toHaveClass("ms-1");

    // 趋势查询被禁用，粒度显式置空；饼图只读不带 granularity 的模型汇总。
    const trendOptions = usageMocks.trends.mock.lastCall?.[2];
    expect(trendOptions).toMatchObject({ enabled: false });
    expect(trendOptions.granularity).toBeUndefined();
    const modelOptions = usageMocks.models.mock.lastCall?.[2];
    expect(modelOptions).toMatchObject({ enabled: true });
    expect(modelOptions).not.toHaveProperty("granularity");
    expect(container.querySelector(".recharts-area")).toBeNull();
    expect(container.querySelector(".recharts-bar-rectangle")).toBeNull();
  });

  it("lays eight models out in two columns and four column-major rows", () => {
    usageMocks.models.mockReturnValue({
      data: Array.from({ length: 8 }, (_, index) => ({
        model: `model-${index + 1}`,
        totalTokens: 800 - index * 50,
        requestCount: 8 - index,
        totalCost: "0.10",
      })),
      isLoading: false,
    });
    render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        chartType="pie"
        refreshIntervalMs={0}
      />,
    );

    const legend = screen.getByTestId("usage-trend-pie-legend");
    expect(legend).toHaveClass("grid-flow-col");
    expect(legend.style.gridTemplateRows).toBe("repeat(4, minmax(0, auto))");
    expect(legend.style.gridTemplateColumns).toBe("repeat(2, minmax(0, 1fr))");
    expect(
      [...legend.querySelectorAll("li > span:nth-child(2)")].map(
        (item) => item.textContent,
      ),
    ).toEqual([
      "model-1",
      "model-2",
      "model-3",
      "model-4",
      "model-5",
      "model-6",
      "model-7",
      "model-8",
    ]);
  });

  it("shows loading instead of previous-range placeholder data while switching ranges", () => {
    usageMocks.models.mockReturnValue({
      data: STATS,
      isLoading: false,
      isPlaceholderData: true,
    });
    const { container } = render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        chartType="pie"
        granularity="1h"
        refreshIntervalMs={0}
      />,
    );

    expect(screen.getByTestId("usage-trend-pie-loading")).toBeInTheDocument();
    expect(screen.queryByTestId("usage-trend-pie")).toBeNull();
    expect(screen.queryByTestId("usage-trend-pie-legend")).toBeNull();
    expect(container.querySelector(".recharts-pie")).toBeNull();
  });

  it("shows the shared empty state when no model has positive usage", () => {
    usageMocks.models.mockReturnValue({
      data: [
        { model: "idle", totalTokens: 0, requestCount: 0, totalCost: "0" },
      ],
      isLoading: false,
    });
    render(
      <UsageTrendChart
        range={{ preset: "today" }}
        metric="tokens"
        chartType="pie"
        refreshIntervalMs={0}
      />,
    );
    expect(screen.getByText("usage.noData")).toBeInTheDocument();
    expect(screen.queryByTestId("usage-trend-pie")).toBeNull();
  });
});
