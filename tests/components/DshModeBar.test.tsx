import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { DshModeBar } from "@/components/providers/DshModeBar";
import { DshRelayNotice } from "@/components/providers/DshRelayNotice";
import { DshRelayPanel } from "@/components/providers/DshRelaySheet";
import type { Provider } from "@/types";
import type { DshRelayStatus } from "@/lib/api/dsh";
import type { ProvidersQueryData } from "@/lib/query";

const mocks = vi.hoisted(() => ({
  relay: undefined as DshRelayStatus | undefined,
  providers: {
    providers: {},
    currentProviderId: "",
  } as ProvidersQueryData,
  pending: false,
  mutateAsync: vi.fn(),
  restoreAsync: vi.fn(),
  success: vi.fn(),
  warning: vi.fn(),
  error: vi.fn(),
}));

vi.mock("@/lib/query", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/query")>()),
  // 后端已无 get_dsh_current_state：当前供应商走供应商列表查询。
  useProvidersQuery: () => ({ data: mocks.providers }),
}));

vi.mock("@/lib/query/dsh", () => ({
  relayedCount: (status: DshRelayStatus) =>
    status.providers.filter((provider) => provider.relayed).length,
  useDshRelayStatus: () => ({
    data: mocks.relay,
    refetch: vi.fn(),
    isLoading: false,
    isFetching: false,
  }),
  useSetDshRelay: () => ({
    mutateAsync: mocks.mutateAsync,
    isPending: mocks.pending,
  }),
  useSetDshRestoreOnExit: () => ({
    mutateAsync: mocks.restoreAsync,
    isPending: false,
  }),
  useDshRelaySelfCheck: () => ({
    data: {
      enabled: true,
      attached: true,
      proxyRunning: true,
      proxyPort: 15721,
      relayBaseUrl: "http://127.0.0.1:15721",
      liveProviders: 1,
      staleProviders: [],
      issues: [],
      repaired: [],
      ok: true,
    },
    isFetching: false,
    isError: false,
    refetch: vi.fn(),
  }),
  useRepairDshRelay: () => ({
    isPending: false,
    isSuccess: false,
    mutateAsync: vi.fn(),
  }),
}));
vi.mock("sonner", () => ({
  toast: {
    success: mocks.success,
    warning: mocks.warning,
    error: mocks.error,
  },
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string) =>
      (
        ({
          "mode.routeSettings": "路由設定",
          "dshRelay.settingsTitle": "路由設定",
          "dshRelay.restoreLabel": "退出 CC Switch 時自動還原直連位址",
          "dshRelay.statusTitle": "狀態",
          "dshRelay.selfCheck.title": "狀態自檢",
        }) as Record<string, string>
      )[key] ?? key,
  }),
}));

const gateway: Provider = {
  id: "gateway",
  name: "Gateway",
  settingsConfig: {
    model: "model-a",
    models: { "model-a": {}, "model-b": {} },
  },
};

const directStatus: DshRelayStatus = {
  relayEnabled: false,
  restoreOnExit: true,
  attached: false,
  baseUrl: null,
  providers: [],
};
const routeStatus: DshRelayStatus = {
  ...directStatus,
  relayEnabled: true,
  attached: true,
  baseUrl: "http://127.0.0.1:15721",
  providers: [
    {
      providerId: "gateway",
      name: "Gateway",
      originalBaseUrl: "https://api.example.com/v1",
      relayBaseUrl: "http://127.0.0.1:15721/dsh/gateway",
      relayed: true,
    },
  ],
};

beforeEach(() => {
  mocks.relay = directStatus;
  mocks.providers = {
    providers: { gateway },
    currentProviderId: "gateway",
  };
  mocks.pending = false;
  mocks.mutateAsync.mockReset().mockResolvedValue(routeStatus);
  mocks.restoreAsync.mockReset().mockResolvedValue(routeStatus);
  mocks.success.mockReset();
  mocks.warning.mockReset();
  mocks.error.mockReset();
});

function renderBar(view: "providers" | "dshRelay" = "providers") {
  const onViewChange = vi.fn();
  const element = (next: "providers" | "dshRelay") => (
    <DshModeBar view={next} onViewChange={onViewChange} />
  );
  const result = render(element(view));
  return {
    ...result,
    onViewChange,
    changeView: (next: "providers" | "dshRelay") =>
      result.rerender(element(next)),
  };
}

describe("DshModeBar", () => {
  it("switches the viewed pill without changing the connection mode", () => {
    const { onViewChange, changeView } = renderBar();
    const group = screen.getByRole("group", { name: "mode.tabsLabel" });
    const direct = within(group).getByRole("button", {
      name: /mode.names.direct/,
    });
    const route = within(group).getByRole("button", {
      name: /mode.names.route/,
    });
    expect(within(group).getAllByRole("button")).toHaveLength(2);
    expect(direct).toHaveAttribute("aria-pressed", "true");
    expect(route).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(route);
    expect(onViewChange).toHaveBeenCalledWith("dshRelay");
    changeView("dshRelay");
    expect(route).toHaveAttribute("aria-pressed", "true");
    expect(direct).toHaveAttribute("aria-pressed", "false");
    expect(mocks.mutateAsync).not.toHaveBeenCalled();
  });

  it("has a stable mode row and no switch in it", () => {
    const { container } = renderBar();
    const row = container.querySelector('[data-scope="dsh-mode"]');
    expect(row).toBeInTheDocument();
    const group = within(row as HTMLElement).getByRole("group", {
      name: "mode.tabsLabel",
    });
    expect(group).toHaveAttribute("data-tour", "mode-tabs");
    expect(within(group).getAllByRole("button")).toHaveLength(2);
    expect(row?.querySelector('[role="switch"]')).toBeNull();
  });

  it("names the current provider and model while in direct mode", () => {
    renderBar();
    expect(screen.getByText("mode.status.directLead")).toBeInTheDocument();
    expect(screen.getByText("Gateway · model-a")).toBeInTheDocument();
  });

  it("shows active-route status only while viewing route", () => {
    mocks.relay = routeStatus;
    const { changeView } = renderBar("dshRelay");
    expect(screen.getByText("mode.status.routeLead")).toBeInTheDocument();
    expect(screen.getByText("→ Gateway")).toBeInTheDocument();
    changeView("providers");
    expect(screen.queryByText("mode.status.routeLead")).not.toBeInTheDocument();
    const route = screen.getByRole("button", { name: /mode.names.route/ });
    expect(route).toHaveClass("text-route-text");
    expect(route).toHaveAttribute("aria-pressed", "false");
  });

  it("does not offer routing settings in detached direct view", () => {
    renderBar();
    expect(
      screen.queryByRole("button", { name: "路由設定" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("offers to start routing when viewing route while DSH is still direct", () => {
    const { container } = renderBar("dshRelay");
    expect(screen.getByText("dshRelay.relayDescription")).toBeInTheDocument();
    // 通知和页面正文同宽；不能再次被通用滚动区的 px-6 缩进。
    expect(
      container.querySelector('[data-scope="dsh-mode"] > .mx-6'),
    ).not.toBeNull();
    const start = screen.getByRole("button", { name: "mode.activate.route" });
    expect(start).toBeEnabled();
    fireEvent.click(start);
    expect(mocks.mutateAsync).toHaveBeenCalledWith(true);
  });

  it("offers to return to direct when viewing providers while route is active", () => {
    mocks.relay = routeStatus;
    renderBar("providers");
    expect(screen.getByText("dshRelay.directNoticeHint")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "mode.activate.direct" }),
    );
    expect(mocks.mutateAsync).toHaveBeenCalledWith(false);
  });

  it("opens routing settings and its only restore switch when route is active", () => {
    mocks.relay = routeStatus;
    const { container } = renderBar("dshRelay");
    fireEvent.click(screen.getByRole("button", { name: "路由設定" }));
    const sheet = screen.getByRole("dialog", { name: "路由設定" });
    expect(
      within(sheet).getByRole("heading", { name: "路由設定" }),
    ).toBeInTheDocument();
    expect(
      within(sheet).getByRole("switch", {
        name: "退出 CC Switch 時自動還原直連位址",
      }),
    ).toBeInTheDocument();
    expect(within(sheet).getAllByRole("switch")).toHaveLength(1);
    expect(
      container.querySelector('[data-scope="dsh-mode"] [role="switch"]'),
    ).toBeNull();
    expect(mocks.mutateAsync).not.toHaveBeenCalled();
  });

  it("offers question-mark help for the two connection modes", () => {
    renderBar();
    fireEvent.click(
      screen.getByRole("button", { name: "dshRelay.help.title" }),
    );
    const help = screen.getByRole("tooltip");
    expect(within(help).getByText("dshRelay.help.direct")).toBeInTheDocument();
    expect(within(help).getByText("dshRelay.help.route")).toBeInTheDocument();
    expect(
      within(help).queryByText("dshRelay.help.stack"),
    ).not.toBeInTheDocument();
  });
});

describe("DshRelayPanel", () => {
  it("shows the provider-list preview instead of a blank panel before routing is attached", () => {
    mocks.relay = directStatus;
    render(<DshRelayPanel fallback={<div>route-preview-provider-list</div>} />);
    expect(screen.getByText("route-preview-provider-list")).toBeInTheDocument();
    expect(
      screen.queryByRole("switch", {
        name: "退出 CC Switch 時自動還原直連位址",
      }),
    ).not.toBeInTheDocument();
  });

  it("keeps providers visible when attached and folds live status until requested", () => {
    mocks.relay = routeStatus;
    render(<DshRelayPanel fallback={<div>route-preview-provider-list</div>} />);
    expect(screen.getByText("route-preview-provider-list")).toBeInTheDocument();
    expect(
      screen.getByRole("switch", { name: "退出 CC Switch 時自動還原直連位址" }),
    ).toBeInTheDocument();
    const toggle = screen.getByRole("button", { name: "狀態" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(
      screen.queryByText("dshRelay.attachedLabel"),
    ).not.toBeInTheDocument();
    expect(screen.queryByText(/127\.0\.0\.1:15721/)).not.toBeInTheDocument();
    expect(screen.queryByText("狀態自檢")).not.toBeInTheDocument();

    fireEvent.click(toggle);

    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("route-preview-provider-list")).toBeInTheDocument();
    expect(screen.getByText("dshRelay.attachedLabel")).toBeInTheDocument();
    expect(screen.getByText("狀態自檢")).toBeInTheDocument();
    // 同一地址同时出现在当前位址、Provider 明细和自检行。
    expect(screen.getAllByText(/127\.0\.0\.1:15721/).length).toBeGreaterThan(0);
    expect(screen.getAllByText(/api\.example\.com/).length).toBeGreaterThan(0);
  });
});

describe("DshRelayNotice", () => {
  it("enables route from its notice without changing it from a pill", async () => {
    render(<DshRelayNotice view="route" />);
    expect(screen.getByText("dshRelay.relayDescription")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "mode.activate.route" }),
    );
    await waitFor(() => expect(mocks.mutateAsync).toHaveBeenCalledWith(true));
    await waitFor(() =>
      expect(mocks.success).toHaveBeenCalledWith("dshRelay.relayEnabled"),
    );
  });

  it("restores direct mode from its notice", async () => {
    mocks.relay = routeStatus;
    mocks.mutateAsync.mockResolvedValue(directStatus);
    render(<DshRelayNotice view="direct" />);
    expect(screen.getByText("dshRelay.directNoticeHint")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "mode.activate.direct" }),
    );
    await waitFor(() => expect(mocks.mutateAsync).toHaveBeenCalledWith(false));
    await waitFor(() =>
      expect(mocks.success).toHaveBeenCalledWith("dshRelay.relayDisabled"),
    );
  });

  it("does not offer activation for the active view or an unreadable status", () => {
    const { container, rerender } = render(<DshRelayNotice view="direct" />);
    expect(container).toBeEmptyDOMElement();
    mocks.relay = undefined;
    rerender(<DshRelayNotice view="route" />);
    expect(container).toBeEmptyDOMElement();
  });

  it("disables activation while a mutation is pending", () => {
    mocks.pending = true;
    render(<DshRelayNotice view="route" />);
    expect(
      screen.getByRole("button", { name: "mode.activate.route" }),
    ).toBeDisabled();
  });

  it("reports activation errors without a success toast", async () => {
    mocks.mutateAsync.mockRejectedValue(new Error("relay blocked"));
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      render(<DshRelayNotice view="route" />);
      fireEvent.click(
        screen.getByRole("button", { name: "mode.activate.route" }),
      );
      await waitFor(() =>
        expect(mocks.error).toHaveBeenCalledWith("dshRelay.relayFailed"),
      );
      expect(mocks.success).not.toHaveBeenCalled();
    } finally {
      error.mockRestore();
    }
  });
});
