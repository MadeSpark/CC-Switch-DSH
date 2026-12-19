import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ComponentProps } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  UsageDashboard,
  resetUsageSyncClockForTests,
} from "@/components/usage/UsageDashboard";
import type { UsageGranularity } from "@/lib/usageRange";
import type { UsageRangeSelection } from "@/types/usage";
import { createTestQueryClient } from "../utils/testQueryClient";

const usageTrendChartMock = vi.hoisted(() => vi.fn());
const useProviderStatsMock = vi.hoisted(() => vi.fn());
const useModelStatsMock = vi.hoisted(() => vi.fn());
const useSummaryByAppMock = vi.hoisted(() => vi.fn());
const usageHeroMock = vi.hoisted(() => vi.fn());
const usageApiMock = vi.hoisted(() => ({
  getUsageSummary: vi.fn(),
  syncSessionUsage: vi.fn(),
  getSessionUsageLastSync: vi.fn(),
  rebuildCodexUsage: vi.fn(),
}));

// t 要稳定：真实的 i18next 也只在切语言时换 t；defaultValue 不参与 key 拼接
vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: unknown) => {
      if (typeof options === "string") return options;
      if (options && typeof options === "object") {
        const values = Object.entries(options as Record<string, unknown>)
          .filter(([name]) => name !== "defaultValue")
          .map(([, value]) => String(value));
        return values.length ? `${key}:${values.join(",")}` : key;
      }
      return key;
    },
    i18n: { resolvedLanguage: "en", language: "en" },
  }),
}));

vi.mock("sonner", () => ({
  toast: { success: vi.fn(), warning: vi.fn(), error: vi.fn() },
}));

vi.mock("@/hooks/useUsageEventBridge", () => ({
  useUsageEventBridge: () => {},
}));

vi.mock("@/lib/api/usage", () => ({ usageApi: usageApiMock }));

vi.mock("@/lib/query/usage", async () => {
  const actual =
    await vi.importActual<typeof import("@/lib/query/usage")>(
      "@/lib/query/usage",
    );
  return {
    ...actual,
    useProviderStats: (...args: unknown[]) => useProviderStatsMock(...args),
    useModelStats: (...args: unknown[]) => useModelStatsMock(...args),
    useUsageSummaryByApp: (...args: unknown[]) => useSummaryByAppMock(...args),
  };
});

vi.mock("@/components/usage/UsageHero", () => ({
  UsageHero: (props: unknown) => {
    usageHeroMock(props);
    return <div data-testid="usage-hero" />;
  },
}));

vi.mock("@/components/usage/UsageTrendChart", () => ({
  UsageTrendChart: (props: { granularity?: UsageGranularity }) => {
    usageTrendChartMock(props);
    return <div data-testid="usage-trend" />;
  },
}));

vi.mock("@/components/usage/UsageHeatmap", () => ({
  UsageHeatmap: () => <div data-testid="usage-heatmap" />,
}));

// 只换表格：模块里的应用名解析是真的，useAppNameResolver 依赖它
vi.mock("@/components/usage/RequestLogTable", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/components/usage/RequestLogTable")>();
  return {
    ...actual,
    RequestLogTable: () => <div data-testid="request-log-table" />,
  };
});

vi.mock("@/components/usage/RequestDetailPanel", () => ({
  RequestDetailPanel: () => null,
}));

vi.mock("@/components/usage/ProviderStatsTable", () => ({
  ProviderStatsTable: () => <div data-testid="provider-stats-table" />,
}));

vi.mock("@/components/usage/ModelStatsTable", () => ({
  ModelStatsTable: () => <div data-testid="model-stats-table" />,
}));

vi.mock("@/components/usage/PricingConfigPanel", () => ({
  PricingConfigPanel: () => <div data-testid="pricing-config-panel" />,
}));

vi.mock("@/components/usage/UsageDateRangePicker", () => ({
  UsageDateRangePicker: ({
    triggerLabel,
    onApply,
  }: {
    triggerLabel: string;
    onApply: (selection: UsageRangeSelection) => void;
  }) => (
    <>
      <button type="button" data-testid="range-trigger">
        {triggerLabel}
      </button>
      {(["today", "1d", "7d", "14d", "all"] as const).map((preset) => (
        <button key={preset} type="button" onClick={() => onApply({ preset })}>
          {`pick-${preset}`}
        </button>
      ))}
      <button
        type="button"
        onClick={() =>
          onApply({
            preset: "custom",
            customStartDate: 1_700_000_000,
            customEndDate: 1_700_000_000 + 3 * 24 * 60 * 60,
          })
        }
      >
        pick-custom-short
      </button>
    </>
  ),
}));

// 应用名解析要读一次自定义应用列表；这些用例不关心自定义应用
vi.mock("@/lib/query/customApps", () => ({
  useCustomAppsQuery: () => ({ data: [] }),
}));

vi.mock("@/lib/query/proxy", () => ({
  useGlobalProxyConfig: () => ({
    data: { enableLogging: true },
    isLoading: false,
  }),
}));

const renderDashboard = (props: ComponentProps<typeof UsageDashboard> = {}) => {
  const queryClient = createTestQueryClient();
  return render(
    <QueryClientProvider client={queryClient}>
      <UsageDashboard {...props} />
    </QueryClientProvider>,
  );
};

const granularityButton = () =>
  screen.getByRole("button", { name: "usage.granularity.label" });

const lastChartGranularity = () =>
  usageTrendChartMock.mock.lastCall?.[0]?.granularity as
    | UsageGranularity
    | undefined;

// 下拉里的粒度项是 Radix 菜单项，jsdom 没有 scrollIntoView
const pickGranularity = async (
  user: ReturnType<typeof userEvent.setup>,
  option: UsageGranularity,
) => {
  await user.click(granularityButton());
  await user.click(
    await screen.findByRole("menuitem", {
      name: `usage.granularity.${option}`,
    }),
  );
};

describe("UsageDashboard 趋势粒度", () => {
  beforeEach(() => {
    window.localStorage.clear();
    resetUsageSyncClockForTests();
    Element.prototype.scrollIntoView = vi.fn();
    usageTrendChartMock.mockReset();
    usageHeroMock.mockReset();
    useProviderStatsMock.mockReset().mockReturnValue({ data: [] });
    useModelStatsMock.mockReset().mockReturnValue({ data: [] });
    useSummaryByAppMock.mockReset().mockReturnValue({ data: [] });
    usageApiMock.getUsageSummary.mockReset().mockResolvedValue({
      totalRequests: 5,
      totalCost: "0",
      totalInputTokens: 1,
      totalOutputTokens: 1,
      totalCacheCreationTokens: 0,
      totalCacheReadTokens: 0,
      successRate: 100,
      realTotalTokens: 2,
      cacheHitRate: 0,
    });
    usageApiMock.getSessionUsageLastSync.mockReset().mockResolvedValue(null);
    usageApiMock.syncSessionUsage.mockReset().mockResolvedValue({
      imported: 0,
      skipped: 0,
      filesScanned: 0,
      suspectedDuplicates: 0,
      deferredFiles: 0,
      errors: [],
    });
  });

  it("starts on the default granularity of the remembered range", async () => {
    renderDashboard();

    expect(await screen.findByTestId("usage-trend")).toBeInTheDocument();
    expect(granularityButton()).toHaveTextContent("usage.granularity.30m");
    expect(lastChartGranularity()).toBe("30m");
  });

  it("resets the granularity whenever the range changes", async () => {
    const user = userEvent.setup();
    renderDashboard();

    expect(await screen.findByTestId("usage-trend")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "pick-7d" }));
    expect(granularityButton()).toHaveTextContent("usage.granularity.12h");
    expect(lastChartGranularity()).toBe("12h");

    await user.click(screen.getByRole("button", { name: "pick-14d" }));
    expect(granularityButton()).toHaveTextContent("usage.granularity.1d");
    expect(lastChartGranularity()).toBe("1d");

    await user.click(screen.getByRole("button", { name: "pick-custom-short" }));
    expect(lastChartGranularity()).toBe("1h");
  });

  it("keeps a manually picked granularity until the range changes", async () => {
    const user = userEvent.setup();
    renderDashboard();

    expect(await screen.findByTestId("usage-trend")).toBeInTheDocument();

    await pickGranularity(user, "6h");
    expect(granularityButton()).toHaveTextContent("usage.granularity.6h");
    expect(lastChartGranularity()).toBe("6h");

    // 换范围才回到默认
    await user.click(screen.getByRole("button", { name: "pick-today" }));
    expect(lastChartGranularity()).toBe("30m");
    expect(granularityButton()).toHaveTextContent("usage.granularity.30m");
  });

  it("hides the control on the all-time range and restores it afterwards", async () => {
    const user = userEvent.setup();
    renderDashboard();

    expect(await screen.findByTestId("usage-trend")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "pick-all" }));
    expect(
      screen.queryByRole("button", { name: "usage.granularity.label" }),
    ).not.toBeInTheDocument();
    expect(await screen.findByTestId("usage-heatmap")).toBeInTheDocument();
    expect(screen.queryByTestId("usage-trend")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "pick-14d" }));
    expect(granularityButton()).toHaveTextContent("usage.granularity.1d");
  });

  it("switches bar / area / pie from the toolbar, persists the setting, and removes granularity for pie", async () => {
    const user = userEvent.setup();
    const onUsageDisplayChange = vi.fn().mockResolvedValue(true);
    renderDashboard({
      usageDisplay: { currency: "CNY", trendChartType: "bar" },
      onUsageDisplayChange,
    });

    expect(await screen.findByTestId("usage-trend")).toBeInTheDocument();
    const styleButton = () =>
      screen.getByRole("button", { name: "usage.display.trendChartType" });
    expect(styleButton()).toHaveTextContent(
      "usage.display.trendChartTypes.bar",
    );

    await user.click(styleButton());
    await user.click(
      await screen.findByRole("menuitem", {
        name: "usage.display.trendChartTypes.area",
      }),
    );
    await waitFor(() =>
      expect(usageTrendChartMock.mock.lastCall?.[0]?.chartType).toBe("area"),
    );
    expect(onUsageDisplayChange).toHaveBeenLastCalledWith({
      currency: "CNY",
      trendChartType: "area",
    });
    await waitFor(() =>
      expect(
        screen.queryByRole("menuitem", {
          name: "usage.display.trendChartTypes.area",
        }),
      ).not.toBeInTheDocument(),
    );
  });

  it("switches a saved area chart to pie, hides granularity, and keeps pie on the all-time range", async () => {
    const user = userEvent.setup();
    const onUsageDisplayChange = vi.fn().mockResolvedValue(true);
    renderDashboard({
      usageDisplay: { currency: "CNY", trendChartType: "area" },
      onUsageDisplayChange,
    });

    expect(await screen.findByTestId("usage-trend")).toBeInTheDocument();
    const styleButton = () =>
      screen.getByRole("button", { name: "usage.display.trendChartType" });
    expect(styleButton()).toHaveTextContent(
      "usage.display.trendChartTypes.area",
    );

    await user.click(styleButton());
    expect(
      screen.queryAllByRole("menuitem").map((el) => el.textContent),
    ).toEqual([
      "usage.display.trendChartTypes.bar",
      "usage.display.trendChartTypes.area",
      "usage.display.trendChartTypes.pie",
    ]);
    await user.click(
      await screen.findByRole("menuitem", {
        name: "usage.display.trendChartTypes.pie",
      }),
    );
    await waitFor(() =>
      expect(usageTrendChartMock.mock.lastCall?.[0]?.chartType).toBe("pie"),
    );
    expect(onUsageDisplayChange).toHaveBeenLastCalledWith({
      currency: "CNY",
      trendChartType: "pie",
    });
    expect(styleButton()).toHaveTextContent(
      "usage.display.trendChartTypes.pie",
    );
    expect(
      screen.queryByRole("button", { name: "usage.granularity.label" }),
    ).not.toBeInTheDocument();

    // 饼图在「全部」范围也不回退到热力图，直接按全量模型汇总。
    await user.click(screen.getByRole("button", { name: "pick-all" }));
    expect(await screen.findByTestId("usage-trend")).toBeInTheDocument();
    expect(screen.queryByTestId("usage-heatmap")).not.toBeInTheDocument();
    expect(usageTrendChartMock.mock.lastCall?.[0]?.chartType).toBe("pie");
  });

  it("keeps the toolbar and statistics content fluid within the centered wide-screen width", async () => {
    const { container } = renderDashboard();
    const chart = await screen.findByTestId("usage-trend");
    const content = chart.closest("section")?.parentElement;
    const toolbar = container.querySelector('[data-tour="usage-filters"]');

    expect(content).toHaveClass(
      "mx-auto",
      "w-full",
      "min-w-0",
      "max-w-[1280px]",
      "flex-col",
    );
    expect(toolbar).toHaveClass(
      "mx-auto",
      "w-full",
      "min-w-0",
      "max-w-[1280px]",
      "flex-wrap",
    );
  });

  it("rolls back the chart style when persisting it fails", async () => {
    const user = userEvent.setup();
    const onUsageDisplayChange = vi.fn().mockResolvedValue(false);
    renderDashboard({
      usageDisplay: { trendChartType: "bar" },
      onUsageDisplayChange,
    });
    expect(await screen.findByTestId("usage-trend")).toBeInTheDocument();

    await user.click(
      screen.getByRole("button", { name: "usage.display.trendChartType" }),
    );
    await user.click(
      await screen.findByRole("menuitem", {
        name: "usage.display.trendChartTypes.pie",
      }),
    );
    await waitFor(() =>
      expect(usageTrendChartMock.mock.lastCall?.[0]?.chartType).toBe("bar"),
    );
    expect(granularityButton()).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "usage.granularity.label" }),
    ).toHaveTextContent("usage.granularity.30m");
  });
});
