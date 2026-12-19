import type { ComponentProps } from "react";
import { screen } from "@testing-library/react";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { describe, expect, it, vi } from "vitest";
import {
  UsageTrendChart,
  attachUsageTrendModelValues,
  buildUsageTrendChartData,
  buildUsageTrendModelSeries,
  type UsageTrendChartPoint,
  type UsageTrendStatLike,
} from "@/components/usage/UsageTrendChart";
import { buildUsageTrendTokenRows } from "@/components/usage/UsageTrendTooltip";

const trendData = vi.hoisted(() => ({ current: [] as UsageTrendStatLike[] }));

vi.mock("recharts", async (importOriginal) => {
  const recharts = await importOriginal<typeof import("recharts")>();
  return {
    ...recharts,
    // jsdom 没有布局，给容器固定尺寸让图表真正画出来
    ResponsiveContainer: (
      props: ComponentProps<typeof recharts.ResponsiveContainer>,
    ) => <recharts.ResponsiveContainer {...props} width={640} height={132} />,
  };
});

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: { defaultValue?: string }) =>
      options?.defaultValue ?? key,
    i18n: { resolvedLanguage: "en", language: "en" },
  }),
}));

vi.mock("@/lib/query/usage", () => ({
  useUsageTrends: () => ({ data: trendData.current, isLoading: false }),
}));

const stat = (
  date: string,
  models: { model: string; totalTokens: number }[],
): UsageTrendStatLike => ({
  date,
  requestCount: 3,
  totalInputTokens: 40,
  totalOutputTokens: 20,
  totalCacheCreationTokens: 0,
  totalCacheReadTokens: 0,
  totalCost: "0.01",
  models,
});

const SEVEN_DAYS: UsageTrendStatLike[] = [
  stat("2026-09-30T00:00:00Z", [
    { model: "gpt-5", totalTokens: 100 },
    { model: "claude-sonnet-4", totalTokens: 70 },
  ]),
  stat("2026-10-01T00:00:00Z", [
    { model: "gpt-5", totalTokens: 50 },
    { model: "claude-sonnet-4", totalTokens: 90 },
  ]),
];

const chartPoints = (): UsageTrendChartPoint[] =>
  buildUsageTrendChartData(SEVEN_DAYS, {
    isHourly: false,
    dateLocale: "en-US",
    startDate: Math.floor(Date.parse("2026-09-30T00:00:00Z") / 1000),
    endDate: Math.floor(Date.parse("2026-10-01T23:59:59Z") / 1000),
  });

describe("buildUsageTrendModelSeries", () => {
  it("orders models by range total and keeps the point models", () => {
    const series = buildUsageTrendModelSeries(chartPoints());

    // 区间总量：claude-sonnet-4 = 70 + 90 = 160，gpt-5 = 100 + 50 = 150
    expect(series.map((entry) => entry.model)).toEqual([
      "claude-sonnet-4",
      "gpt-5",
    ]);
    expect(series.map((entry) => entry.totalTokens)).toEqual([160, 150]);
  });

  it("folds everything past the cap into one 'other' series", () => {
    const points = buildUsageTrendChartData(
      [
        stat("2026-09-30T00:00:00Z", [
          { model: "a", totalTokens: 400 },
          { model: "b", totalTokens: 300 },
          { model: "c", totalTokens: 200 },
          { model: "d", totalTokens: 100 },
        ]),
      ],
      { isHourly: false, dateLocale: "en-US", startDate: 0, endDate: 0 },
    );

    const series = buildUsageTrendModelSeries(points, 3);
    expect(series.map((entry) => entry.model)).toEqual(["a", "b", null]);
    expect(series.at(-1)?.count).toBe(2);
    expect(series.at(-1)?.totalTokens).toBe(300);
  });

  it("returns no series when the backend gives no per-model split", () => {
    expect(buildUsageTrendModelSeries([])).toEqual([]);
    expect(
      buildUsageTrendModelSeries(
        buildUsageTrendChartData(
          [
            {
              date: "2026-09-30T00:00:00Z",
              totalInputTokens: 1,
              totalOutputTokens: 1,
              totalCacheCreationTokens: 0,
              totalCacheReadTokens: 0,
              totalCost: "0",
            },
          ],
          { isHourly: false, dateLocale: "en-US", startDate: 0, endDate: 0 },
        ),
      ),
    ).toEqual([]);
  });
});

describe("attachUsageTrendModelValues", () => {
  it("puts each bucket's per-model tokens on the series key and folds 'other'", () => {
    const points = chartPoints();
    const series = buildUsageTrendModelSeries(points);
    const rows = attachUsageTrendModelValues(points, series);

    expect(rows[0].modelValues).toEqual({ "model-0": 70, "model-1": 100 });
    expect(rows[1].modelValues).toEqual({ "model-0": 90, "model-1": 50 });
  });
});

describe("UsageTrendChart model breakdown", () => {
  it("stacks one bar per model and shows the model legend", () => {
    trendData.current = SEVEN_DAYS;
    const { container } = render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        refreshIntervalMs={0}
      />,
    );

    // 每个模型一段 Bar（同一个 stackId），柱内按模型的 token 总量堆叠
    expect(container.querySelectorAll(".recharts-bar")).toHaveLength(2);
    const legend = screen.getByTestId("usage-trend-model-legend");
    expect(legend.textContent).toContain("模型");
    expect(legend.textContent).toContain("gpt-5");
    expect(legend.textContent).toContain("claude-sonnet-4");
  });

  it("draws one distinct colored curve per model in area mode without a total overlay", () => {
    trendData.current = SEVEN_DAYS;
    const { container } = render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        chartType="area"
        refreshIntervalMs={0}
      />,
    );

    // Recharts 把 class/testid 同时落到面积填充与描边两条 path；曲线只取后者。
    const curves = [
      ...container.querySelectorAll(
        '.recharts-area-curve[data-testid="usage-trend-model-curve"]',
      ),
    ];
    expect(curves).toHaveLength(2);
    const colors = curves.map((curve) => curve.getAttribute("stroke"));
    expect(colors).toEqual(["#6366F1", "#EC4899"]);
    expect(new Set(colors).size).toBe(2);
    // 每个模型各一个 Area；不再另外画一条总量面积压在模型线上。
    expect(container.querySelectorAll(".recharts-area")).toHaveLength(2);
    expect(
      container.querySelector(
        '.recharts-area-curve[stroke="var(--chart-usage)"]',
      ),
    ).toBeNull();
  });

  it("keeps a single bar when a model filter is applied", () => {
    trendData.current = SEVEN_DAYS;
    const { container } = render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        model="gpt-5"
        refreshIntervalMs={0}
      />,
    );

    expect(container.querySelectorAll(".recharts-bar")).toHaveLength(1);
    expect(
      screen.queryByTestId("usage-trend-model-legend"),
    ).not.toBeInTheDocument();
  });

  it("hides the model split for non-token metrics", () => {
    trendData.current = SEVEN_DAYS;
    const { container } = render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="requests"
        refreshIntervalMs={0}
      />,
    );

    expect(container.querySelectorAll(".recharts-bar")).toHaveLength(1);
    expect(
      screen.queryByTestId("usage-trend-model-legend"),
    ).not.toBeInTheDocument();
  });
});

describe("UsageTrendTooltip token rows", () => {
  it("drops the cache-write row when no point writes cache", () => {
    const rows = buildUsageTrendTokenRows(
      {
        inputTokens: 10,
        cacheCreationTokens: 0,
        cacheReadTokens: 5,
        outputTokens: 1,
      },
      false,
    );

    expect(rows.map((row) => row.key)).toEqual([
      "cacheRead",
      "input",
      "output",
    ]);
  });
});
