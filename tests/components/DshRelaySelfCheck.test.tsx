import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { http, HttpResponse } from "msw";
import { toast } from "@/lib/toast";
import { DshRelaySelfCheck } from "@/components/providers/DshRelaySelfCheck";
import type { DshRelayHealth } from "@/lib/api/dsh";
import { server } from "../msw/server";

vi.mock("@/lib/toast", () => ({
  toast: {
    success: vi.fn(),
    warning: vi.fn(),
    error: vi.fn(),
  },
}));

const SELF_CHECK = "http://tauri.local/dsh_relay_self_check";

const health = (overrides: Partial<DshRelayHealth> = {}): DshRelayHealth => ({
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
  ...overrides,
});

function renderSelfCheck(enabled = true) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  render(
    <QueryClientProvider client={queryClient}>
      <DshRelaySelfCheck enabled={enabled} />
    </QueryClientProvider>,
  );
}

describe("DshRelaySelfCheck", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("reports a healthy relay on mount and offers to run the check again", async () => {
    const bodies: Array<{ repair?: boolean }> = [];
    server.use(
      http.post(SELF_CHECK, async ({ request }) => {
        bodies.push((await request.json()) as { repair?: boolean });
        return HttpResponse.json(health());
      }),
    );

    renderSelfCheck();

    expect(await screen.findByText("dshRelay.selfCheck.ok")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "dshRelay.selfCheck.run" }),
    ).toBeInTheDocument();
    expect(bodies).toEqual([{ repair: false }]);
    expect(toast.success).not.toHaveBeenCalled();
  });

  it("turns the button into a repair action, reruns with repair=true and counts what was fixed", async () => {
    const bodies: Array<{ repair?: boolean }> = [];
    let repaired = false;
    server.use(
      http.post(SELF_CHECK, async ({ request }) => {
        const body = (await request.json()) as { repair?: boolean };
        bodies.push(body);
        if (body.repair !== true) {
          return HttpResponse.json(
            health({ ok: false, issues: ["proxy_down", "port_mismatch"] }),
          );
        }
        repaired = true;
        return HttpResponse.json(
          health({ ok: true, issues: [], repaired: ["proxy_down", "port_mismatch"] }),
        );
      }),
    );

    renderSelfCheck();

    expect(
      await screen.findByText("dshRelay.selfCheck.issuesFound"),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("dshRelay.selfCheck.ok"),
    ).not.toBeInTheDocument();

    const repairButton = screen.getByRole("button", {
      name: "dshRelay.selfCheck.repair",
    });
    expect(repairButton).toBeEnabled();
    fireEvent.click(repairButton);

    await waitFor(() => expect(repaired).toBe(true));
    expect(bodies[0]).toEqual({ repair: false });
    expect(bodies[1]).toEqual({ repair: true });

    expect(
      await screen.findByText("dshRelay.selfCheck.repaired"),
    ).toBeInTheDocument();
    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith("dshRelay.selfCheck.repaired"),
    );
    expect(toast.error).not.toHaveBeenCalled();
  });

  it("shows the failure text instead of a status when the command rejects", async () => {
    server.use(
      http.post(SELF_CHECK, () => new HttpResponse(null, { status: 500 })),
    );

    renderSelfCheck();

    expect(
      await screen.findByText("dshRelay.selfCheck.failed"),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "dshRelay.selfCheck.run" }),
    ).toBeEnabled();
  });

  it("stays inert while the relay is disabled and sends no request", async () => {
    const bodies: unknown[] = [];
    server.use(
      http.post(SELF_CHECK, async ({ request }) => {
        bodies.push(await request.json());
        return HttpResponse.json(health());
      }),
    );

    renderSelfCheck(false);

    expect(
      screen.getByText("dshRelay.selfCheck.disabledHint"),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();

    // 给自动轮询/聚焦一个触发机会也不该发出请求
    await waitFor(
      () => expect(screen.getByText("dshRelay.selfCheck.disabledHint")).toBeInTheDocument(),
      { timeout: 300 },
    );
    expect(bodies).toHaveLength(0);
  });
});
