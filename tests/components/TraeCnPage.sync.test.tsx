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

  it("keeps a manual resync entry when the automatic sync fails", async () => {
    vi.mocked(traeCnApi.apply).mockRejectedValue(new Error("boom"));
    vi.mocked(traeCnApi.getState).mockResolvedValue({
      mode: "direct",
      activeProviderId: null,
      applied: [],
      lastAppliedAt: null,
      auth: { signedIn: true, account: "tester" },
    });
    vi.mocked(traeCnApi.listProviders).mockResolvedValue([provider]);

    const { findByText, getByRole } = render(<TraeCnPage />);

    expect(
      await findByText("同步到 Trae 失败，可点右上角「重新同步」。"),
    ).toBeInTheDocument();
    expect(getByRole("button", { name: "重新同步" })).toBeInTheDocument();
    // 失败后不自动重试，等用户手动点。
    await new Promise((resolve) => setTimeout(resolve, 900));
    expect(traeCnApi.apply).toHaveBeenCalledTimes(1);
  });
});
