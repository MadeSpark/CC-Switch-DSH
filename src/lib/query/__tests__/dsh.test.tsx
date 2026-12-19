import { describe, expect, it, vi, beforeEach } from "vitest";
import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { dshKeys, useSetDshRelay } from "@/lib/query/dsh";
import { proxyKeys } from "@/lib/query/proxy";

describe("useSetDshRelay", () => {
  beforeEach(() => invokeMock.mockReset());

  it("开关中转后重读代理服务状态", async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    // 侧栏此前读到「服务没在运行」；开中转时后端才把本地路由拉起来。
    // 不重读的话侧栏会一直挂着「需要处理」红点，路由模式的样子就丢了。
    client.setQueryData(proxyKeys.status, { running: false });
    expect(client.getQueryState(proxyKeys.status)?.isInvalidated).toBe(false);

    invokeMock.mockResolvedValue({
      relayEnabled: true,
      restoreOnExit: true,
      attached: true,
      baseUrl: "http://127.0.0.1:15721/dsh",
      providers: [],
    });

    const { result } = renderHook(() => useSetDshRelay(), {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });

    await act(async () => {
      await result.current.mutateAsync(true);
    });

    await waitFor(() =>
      expect(client.getQueryState(proxyKeys.status)?.isInvalidated).toBe(true),
    );
    expect(client.getQueryData(dshKeys.relayStatus)).toMatchObject({
      attached: true,
    });
  });
});
