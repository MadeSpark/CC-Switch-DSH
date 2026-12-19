import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import {
  ProviderForm,
  type ProviderFormValues,
} from "@/components/providers/forms/ProviderForm";
import { createTestQueryClient } from "../utils/testQueryClient";

// 表单里的提示统一走 @/lib/toast（它自己再包 sonner），这里换成空实现。
vi.mock("@/lib/toast", () => ({
  toast: { error: vi.fn(), success: vi.fn(), warning: vi.fn(), info: vi.fn() },
}));

function renderForm(onSubmit: (values: ProviderFormValues) => void) {
  return render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ProviderForm
        appId="trae-cn"
        providerId="deepseek"
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={vi.fn()}
        initialData={{
          name: "DeepSeek",
          websiteUrl: "https://deepseek.com",
          notes: "note",
          settingsConfig: {
            baseUrl: "https://api.deepseek.com/v1",
            apiKey: "sk-test",
            apiFormat: "anthropic",
            defaultModel: "deepseek-v4-pro",
            endpointCandidates: [],
            models: [
              {
                id: "deepseek-v4-pro",
                name: "DeepSeek V4 Pro",
                contextWindow: 131072,
                maxOutputTokens: 8192,
                reasoningParameter: "reasoning_effort",
                reasoningEfforts: ["low", "high"],
              },
            ],
          },
        }}
      />
    </QueryClientProvider>,
  );
}

describe("Trae CN provider form", () => {
  it("renders the shared Codex-style fields and submits settingsConfig", async () => {
    const onSubmit = vi.fn();
    const { container } = renderForm(onSubmit);

    expect(
      container.querySelector<HTMLInputElement>('input[name="name"]')?.value,
    ).toBe("DeepSeek");
    expect(screen.getByLabelText("API Key")).toHaveValue("sk-test");
    expect(
      container.querySelector<HTMLInputElement>("#trae-cn-base-url")?.value,
    ).toBe("https://api.deepseek.com/v1");
    expect(screen.getByText("最大上下文")).toBeInTheDocument();
    expect(screen.getByText("最大输出")).toBeInTheDocument();
    expect(
      container.querySelector("#trae-cn-api-format")?.textContent,
    ).toContain("Anthropic Messages");
    expect(
      screen.getByRole("button", { name: "一键匹配预设" }),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    const values = onSubmit.mock.calls[0][0] as ProviderFormValues;
    const settings = JSON.parse(values.settingsConfig);
    expect(values.name).toBe("DeepSeek");
    expect(settings).toMatchObject({
      baseUrl: "https://api.deepseek.com/v1",
      apiKey: "sk-test",
      apiFormat: "anthropic",
      defaultModel: "deepseek-v4-pro",
    });
    expect(settings.models).toHaveLength(1);
    expect(settings.models[0]).toMatchObject({
      id: "deepseek-v4-pro",
      contextWindow: 131072,
      reasoningEfforts: ["low", "high"],
    });
  });
});
