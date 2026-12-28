import type { ComponentProps } from "react";
import { act, screen } from "@testing-library/react";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  UsageTrendChart,
  getUsageBarAnimationDelayMs,
  type UsageTrendStatLike,
} from "@/components/usage/UsageTrendChart";

const mocks = vi.hoisted(() => ({
  trends: vi.fn(),
  models: vi.fn(),
  captures: {
    areas: [] as Record<string, unknown>[],
    bars: [] as Record<string, unknown>[],
    pies: [] as Record<string, unknown>[],
  },
}));

// 捕获送入真实 Recharts 的动画参数；DOM 仍由同一个 Recharts 渲染。
vi.mock("recharts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("recharts")>();
  const React = await import("react");
  const record = (target: Record<string, unknown>[], props: unknown) =>
    target.push(props as Record<string, unknown>);
  const Area = (props: ComponentProps<typeof actual.Area>) => {
    record(mocks.captures.areas, props);
    return React.createElement(actual.Area, props);
  };
  const Bar = (props: ComponentProps<typeof actual.Bar>) => {
    record(mocks.captures.bars, props);
    return React.createElement(actual.Bar, props);
  };
  const Pie = (props: ComponentProps<typeof actual.Pie>) => {
    record(mocks.captures.pies, props);
    return React.createElement(actual.Pie, props);
  };
  return { ...actual, Area, Bar, Pie };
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
  useUsageTrends: (...args: unknown[]) => mocks.trends(...args),
  useModelStats: (...args: unknown[]) => mocks.models(...args),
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

const TREND: UsageTrendStatLike[] = [
  stat("2026-09-30T00:00:00Z", [
    { model: "gpt-5", totalTokens: 100 },
    { model: "claude-sonnet-4", totalTokens: 70 },
  ]),
  stat("2026-10-01T00:00:00Z", [
    { model: "gpt-5", totalTokens: 50 },
    { model: "claude-sonnet-4", totalTokens: 90 },
  ]),
];

const STATS = [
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

const originalMatchMedia = window.matchMedia;
function setReducedMotion(reduced: boolean) {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn((query: string) => ({
      matches: query.includes("reduce") ? reduced : false,
      media: query,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    })),
  });
}

beforeEach(() => {
  setReducedMotion(false);
  mocks.captures.areas.length = 0;
  mocks.captures.bars.length = 0;
  mocks.captures.pies.length = 0;
  mocks.trends.mockReset().mockReturnValue({ data: TREND, isLoading: false });
  mocks.models.mockReset().mockReturnValue({ data: STATS, isLoading: false });
});

afterEach(() => {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: originalMatchMedia,
  });
});

describe("UsageTrendChart entrance motion", () => {
  it("staggers bars by bucket and keeps each stacked column on one baseline", () => {
    const delayForFour = [0, 1, 2, 3].map((index) =>
      getUsageBarAnimationDelayMs(index, 4),
    );
    expect(delayForFour).toEqual([0, 60, 120, 180]);
    const delayForThirty = Array.from({ length: 30 }, (_, index) =>
      getUsageBarAnimationDelayMs(index, 30),
    );
    expect(delayForThirty[0]).toBe(0);
    expect(delayForThirty[29]).toBe(840);
    expect(
      delayForThirty.every((delay, index) =>
        index === 0 ? delay === 0 : delay > delayForThirty[index - 1],
      ),
    ).toBe(true);
    expect(getUsageBarAnimationDelayMs(-4, 1)).toBe(0);

    const { container } = render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        chartType="bar"
        refreshIntervalMs={0}
      />,
    );
    const bars = Array.from(
      container.querySelectorAll<SVGPathElement>(
        '[data-testid="usage-trend-bar"]',
      ),
    );
    // 两个模型各渲染一组 Bar，每组两个时间桶。
    expect(bars).toHaveLength(4);
    expect(bars.map((bar) => bar.dataset.animationIndex)).toEqual([
      "0",
      "1",
      "0",
      "1",
    ]);
    expect(bars.map((bar) => bar.dataset.animationDelay)).toEqual([
      "0",
      "60",
      "0",
      "60",
    ]);
    expect(bars.every((bar) => bar.classList.contains("usage-trend-bar"))).toBe(
      true,
    );
    expect(
      bars.map((bar) =>
        bar.style.getPropertyValue("--usage-trend-bar-duration"),
      ),
    ).toEqual(["420ms", "420ms", "420ms", "420ms"]);
    // 同一时间桶的两个模型色段共用柱底，因此合成一根完整堆叠柱升起。
    expect(bars[0].dataset.stackBaseline).toBe(bars[2].dataset.stackBaseline);
    expect(bars[1].dataset.stackBaseline).toBe(bars[3].dataset.stackBaseline);
    expect(Number(bars[0].dataset.stackBaseline)).toBeGreaterThan(0);
    // 柱形由 CSS 关键帧驱动，不再交给 Recharts 让所有柱同时生长。
    expect(
      mocks.captures.bars.every((props) => props.isAnimationActive === false),
    ).toBe(true);
  });

  it("draws each model curve left to right with a small staggered start", () => {
    const { container } = render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        chartType="area"
        refreshIntervalMs={0}
      />,
    );
    expect(container.querySelectorAll(".recharts-area")).toHaveLength(2);
    const areas = mocks.captures.areas.slice(-2);
    expect(areas.map((props) => props.isAnimationActive)).toEqual([true, true]);
    expect(areas.map((props) => props.animationBegin)).toEqual([0, 70]);
    expect(areas.map((props) => props.animationDuration)).toEqual([900, 900]);
    expect(areas.map((props) => props.animationEasing)).toEqual([
      "ease-out",
      "ease-out",
    ]);
  });

  it("sweeps pie slices clockwise from twelve o’clock", () => {
    const { container } = render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="cost"
        chartType="pie"
        refreshIntervalMs={0}
      />,
    );
    expect(container.querySelectorAll(".recharts-pie-sector")).toHaveLength(3);
    const pie = mocks.captures.pies.at(-1);
    expect(pie).toMatchObject({
      isAnimationActive: true,
      animationBegin: 0,
      animationDuration: 1000,
      animationEasing: "ease-out",
      startAngle: 90,
      endAngle: -270,
    });
  });

  it("renders final frames immediately when reduced motion is requested", () => {
    setReducedMotion(true);
    const areaView = render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        chartType="area"
        refreshIntervalMs={0}
      />,
    );
    expect(
      mocks.captures.areas
        .slice(-2)
        .every((props) => props.isAnimationActive === false),
    ).toBe(true);
    expect(areaView.container.querySelectorAll(".recharts-area")).toHaveLength(
      2,
    );
    areaView.unmount();

    render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="cost"
        chartType="pie"
        refreshIntervalMs={0}
      />,
    );
    expect(mocks.captures.pies.at(-1)?.isAnimationActive).toBe(false);
    expect(screen.getByTestId("usage-trend-pie")).toBeInTheDocument();
  });
});

describe("UsageTrendChart responsive width", () => {
  it("tracks container resizes with integer SVG widths and disconnects on unmount", () => {
    const originalResizeObserver = globalThis.ResizeObserver;
    let callback: ResizeObserverCallback | undefined;
    let observer: { disconnected: boolean } | undefined;
    class ResizeObserverMock {
      disconnected = false;
      constructor(next: ResizeObserverCallback) {
        callback = next;
        observer = this;
      }
      observe() {}
      unobserve() {}
      disconnect() {
        this.disconnected = true;
      }
    }
    Object.defineProperty(globalThis, "ResizeObserver", {
      configurable: true,
      writable: true,
      value: ResizeObserverMock,
    });
    try {
      const { container, unmount } = render(
        <UsageTrendChart
          range={{ preset: "7d" }}
          metric="cost"
          chartType="area"
          refreshIntervalMs={0}
        />,
      );
      const surface = () =>
        container.querySelector<SVGSVGElement>("svg.recharts-surface");
      expect(callback).toBeDefined();
      act(() => {
        callback?.(
          [{ contentRect: { width: 912.8 } } as ResizeObserverEntry],
          observer as unknown as ResizeObserver,
        );
      });
      expect(surface()).toHaveAttribute("width", "912");
      act(() => {
        callback?.(
          [{ contentRect: { width: 320.9 } } as ResizeObserverEntry],
          observer as unknown as ResizeObserver,
        );
      });
      expect(surface()).toHaveAttribute("width", "320");
      expect(observer?.disconnected).toBe(false);
      unmount();
      expect(observer?.disconnected).toBe(true);
    } finally {
      Object.defineProperty(globalThis, "ResizeObserver", {
        configurable: true,
        writable: true,
        value: originalResizeObserver,
      });
    }
  });

  it("does not replay the entrance when live data replaces bar nodes or adds a model", () => {
    const view = render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        chartType="bar"
        refreshIntervalMs={0}
      />,
    );
    const bars = () =>
      Array.from(
        view.container.querySelectorAll<SVGPathElement>(
          '[data-testid="usage-trend-bar"]',
        ),
      );
    const before = bars();
    expect(before).toHaveLength(4);
    expect(before.every((bar) => bar.dataset.entrance === "true")).toBe(true);

    // A refetch in the same range returns fresh objects, larger values, and a
    // third model. It is still the same live chart, not a new entrance. Recharts
    // keys bars by geometry, so changed bars are genuinely new DOM nodes.
    mocks.trends.mockReturnValue({
      data: [
        stat("2026-09-30T00:00:00Z", [
          { model: "gpt-5", totalTokens: 180 },
          { model: "claude-sonnet-4", totalTokens: 70 },
          { model: "gemini-4", totalTokens: 30 },
        ]),
        stat("2026-10-01T00:00:00Z", [
          { model: "gpt-5", totalTokens: 50 },
          { model: "claude-sonnet-4", totalTokens: 130 },
          { model: "gemini-4", totalTokens: 40 },
        ]),
      ],
      isLoading: false,
    });
    view.rerender(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        chartType="bar"
        refreshIntervalMs={0}
      />,
    );
    const after = bars();
    const mountedAfterRefresh = after.filter((bar) => !before.includes(bar));
    expect(after).toHaveLength(6);
    expect(mountedAfterRefresh.length).toBeGreaterThanOrEqual(4);
    // New nodes carry no entrance marker, so the CSS keyframes cannot start again.
    expect(
      mountedAfterRefresh.every((bar) => !bar.hasAttribute("data-entrance")),
    ).toBe(true);
    // Every changed value gets fresh geometry; a reused node keeps its
    // completed animation, while all the new ones stay at their final height.
    expect(new Set(after.map((bar) => bar.getAttribute("d"))).size).toBe(6);
  });

  it("replays the entrance only after the chart's filter identity changes", () => {
    const view = render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        chartType="bar"
        refreshIntervalMs={0}
      />,
    );
    const before = Array.from(
      view.container.querySelectorAll<SVGPathElement>(
        '[data-testid="usage-trend-bar"]',
      ),
    );
    view.rerender(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        chartType="bar"
        appType="claude"
        refreshIntervalMs={0}
      />,
    );
    const after = Array.from(
      view.container.querySelectorAll<SVGPathElement>(
        '[data-testid="usage-trend-bar"]',
      ),
    );
    expect(after).toHaveLength(4);
    expect(after.every((bar) => !before.includes(bar))).toBe(true);
    expect(after.every((bar) => bar.dataset.entrance === "true")).toBe(true);
  });
});
