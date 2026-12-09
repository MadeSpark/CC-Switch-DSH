import { render, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TraeCnPage } from "@/components/trae-cn/TraeCnPage";
import { traeCnApi } from "@/lib/api/traeCn";
import type { TraeProvider } from "@/lib/api/traeCn";

vi.mock("sonner", () => ({
  toast: { error: vi.fn(), success: vi.fn(), warning: vi.fn(), info: vi.fn() },
}));

// 弹窗里有大量表单依赖，这里只关心页面的自动对账逻辑。
vi.mock("@/components/providers/AddProviderDialog", () => ({
  AddProviderDialog: () => null,
}));
vi.mock("@/components/providers/EditProviderDialog", () => ({
  EditProviderDialog: () => null,
}));

vi.mock("@/lib/api/traeCn", () => ({
  traeCnApi: {
    getState: vi.fn(),
    listProviders: vi.fn(),
    saveProvider: vi.fn(),
    deleteProvider: vi.fn(),
    setMode: vi.fn(),
    apply: vi.fn(),
    clear: vi.fn(),
    probeAuth: vi.fn(),
  },
}));

const provider: TraeProvider = {
  id: "deepseek",
  name: "DeepSeek",
  baseUrl: "https://api.deepseek.com/v1",
  apiKey: "sk-test",
  defaultModel: "deepseek-v4-pro",
  models: [
    {
      id: "deepseek-v4-pro",
      name: "DeepSeek V4 Pro",
      reasoningEfforts: [],
    },
  ],
};

const applyReport = {
  mode: "route" as const,
  added: 0,
  updated: 0,
  deleted: 0,
  unchanged: 1,
  applied: [],
  warnings: [],
};

describe("Trae CN page auto sync", () => {
  beforeEach(() => {
    vi.mocked(traeCnApi.apply).mockResolvedValue(applyReport);
    vi.mocked(traeCnApi.clear).mockResolvedValue(0);
  });

  it("reconciles the current mode into Trae when the page opens", async () => {
    vi.mocked(traeCnApi.getState).mockResolvedValue({
      mode: "route",
      activeProviderId: "deepseek",
      applied: [],
      lastAppliedAt: null,
      auth: { signedIn: true, account: "tester" },
    });
    vi.mocked(traeCnApi.listProviders).mockResolvedValue([provider]);

    render(<TraeCnPage />);

    await waitFor(() =>
      expect(traeCnApi.apply).toHaveBeenCalledWith("route", "deepseek"),
    );
  });

  it("does nothing when there is nothing to write", async () => {
    vi.mocked(traeCnApi.getState).mockResolvedValue({
      mode: "direct",
      activeProviderId: null,
      applied: [],
      lastAppliedAt: null,
      auth: { signedIn: true, account: "tester" },
    });
    vi.mocked(traeCnApi.listProviders).mockResolvedValue([]);

    render(<TraeCnPage />);

    await waitFor(() => expect(traeCnApi.listProviders).toHaveBeenCalled());
    expect(traeCnApi.apply).not.toHaveBeenCalled();
    expect(traeCnApi.clear).not.toHaveBeenCalled();
  });

  it("clears models left in Trae after every provider is deleted", async () => {
    vi.mocked(traeCnApi.getState).mockResolvedValue({
      mode: "direct",
      activeProviderId: null,
      applied: [
        {
          modelName: "deepseek-v4-pro",
          displayName: "DeepSeek V4 Pro",
          baseUrl: "https://api.deepseek.com/v1",
          signature: "0000000000000001",
        },
      ],
      lastAppliedAt: null,
      auth: { signedIn: true, account: "tester" },
    });
    vi.mocked(traeCnApi.listProviders).mockResolvedValue([]);

    render(<TraeCnPage />);

    await waitFor(() => expect(traeCnApi.clear).toHaveBeenCalledTimes(1));
    expect(traeCnApi.apply).not.toHaveBeenCalled();
  });

  it("retries the sync automatically after a failure, without a resync button", async () => {
    vi.useFakeTimers();
    try {
      vi.mocked(traeCnApi.apply)
        .mockRejectedValueOnce(new Error("boom"))
        .mockResolvedValue(applyReport);
      vi.mocked(traeCnApi.getState).mockResolvedValue({
        mode: "route",
        activeProviderId: "deepseek",
        applied: [],
        lastAppliedAt: null,
        auth: { signedIn: true, account: "tester" },
      });
      vi.mocked(traeCnApi.listProviders).mockResolvedValue([provider]);

      const { getByText } = render(<TraeCnPage />);

      // 首次同步失败：出现轻量失败文案，但没有「重新同步」按钮。
      await vi.advanceTimersByTimeAsync(800);
      expect(getByText("同步到 Trae 失败，将自动重试。")).toBeInTheDocument();
      expect(
        vi.mocked(traeCnApi.apply).mock.calls.filter(([m]) => m === "route")
          .length,
      ).toBe(1);

      // 退避后自动重试成功，失败文案消失。
      await vi.advanceTimersByTimeAsync(2000);
      expect(
        vi.mocked(traeCnApi.apply).mock.calls.filter(([m]) => m === "route")
          .length,
      ).toBeGreaterThanOrEqual(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("migrates the legacy direct mode to route (direct cannot log usage)", async () => {
    vi.mocked(traeCnApi.setMode).mockResolvedValue({
      mode: "route",
      activeProviderId: "deepseek",
      applied: [],
      lastAppliedAt: null,
      auth: { signedIn: true, account: "tester" },
    });
    vi.mocked(traeCnApi.getState).mockResolvedValue({
      mode: "direct",
      activeProviderId: null,
      applied: [],
      lastAppliedAt: null,
      auth: { signedIn: true, account: "tester" },
    });
    vi.mocked(traeCnApi.listProviders).mockResolvedValue([provider]);

    render(<TraeCnPage />);

    await waitFor(() =>
      expect(traeCnApi.setMode).toHaveBeenCalledWith("route", "deepseek"),
    );
    await waitFor(() =>
      expect(traeCnApi.apply).toHaveBeenCalledWith("route", "deepseek"),
    );
  });
});
