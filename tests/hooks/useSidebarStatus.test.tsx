import { describe, expect, it, vi, beforeEach } from "vitest";
import { renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";

// 侧栏只关心「代理服务在不在跑」和「DSH 中转有没有接上」，两个都直接给假数据，
// 省掉 Tauri IPC。其余查询给空实现，避免 useQueries 里出现真实的 invoke 调用。
const proxyStatusResult: { data?: { running: boolean } } = { data: undefined };
const dshRelayResult: { data?: { attached: boolean } } = { data: undefined };

vi.mock("@/lib/query/proxy", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/query/proxy")>();
  return { ...actual, useProxyStatusQuery: () => proxyStatusResult };
});

vi.mock("@/lib/query/dsh", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/query/dsh")>();
  return { ...actual, useDshRelayStatus: () => dshRelayResult };
});

vi.mock("@/lib/api/proxy", () => ({
  proxyApi: {
    getAppMode: vi.fn().mockResolvedValue({ mode: "direct" }),
  },
}));

vi.mock("@/lib/query/usage", () => ({
  useUsageSummary: () => ({ data: undefined }),
}));

vi.mock("@/lib/api/auth", () => ({
  authGetStatus: vi.fn().mockResolvedValue({ accounts: [] }),
}));

import { useSidebarStatus } from "@/hooks/useSidebarStatus";

function createClient() {
  return new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
}

function wrapper({ children }: { children: ReactNode }) {
  return (
    <QueryClientProvider client={createClient()}>{children}</QueryClientProvider>
  );
}

describe("useSidebarStatus", () => {
  beforeEach(() => {
    proxyStatusResult.data = undefined;
    dshRelayResult.data = undefined;
  });

  it("中转接着、服务在跑时 DSH 显示路由标签且不报警", () => {
    dshRelayResult.data = { attached: true };
    proxyStatusResult.data = { running: true };
    const { result } = renderHook(() => useSidebarStatus(), { wrapper });
    expect(result.current.appStatus("deepseek-harness")).toEqual({
      mode: "route",
      alert: false,
    });
  });

  it("中转接着、服务停了才报警", () => {
    dshRelayResult.data = { attached: true };
    proxyStatusResult.data = { running: false };
    const { result } = renderHook(() => useSidebarStatus(), { wrapper });
    expect(result.current.appStatus("deepseek-harness")).toEqual({
      mode: "route",
      alert: true,
    });
  });

  it("没接中转时是直连，不报警", () => {
    dshRelayResult.data = { attached: false };
    proxyStatusResult.data = { running: false };
    const { result } = renderHook(() => useSidebarStatus(), { wrapper });
    expect(result.current.appStatus("deepseek-harness")).toEqual({
      mode: "direct",
      alert: false,
    });
  });
});
