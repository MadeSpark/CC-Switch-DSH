import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import type { ComponentProps, PropsWithChildren } from "react";
import { useForm } from "react-hook-form";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { OpenCodeFormFields } from "@/components/providers/forms/OpenCodeFormFields";
import { Form } from "@/components/ui/form";
import type { ModelPreset, ModelPresetParams } from "@/lib/modelPresets";

const presetStore = vi.hoisted(() => ({
  presets: [] as ModelPreset[],
  generic: {} as ModelPresetParams,
}));

vi.mock("@/hooks/useModelPresets", () => ({
  modelPresetQueryKey: ["model-presets"],
  useModelPresets: () => ({
    data: { presets: presetStore.presets, generic: presetStore.generic },
    presets: presetStore.presets,
    generic: presetStore.generic,
    isLoading: false,
    isError: false,
    isSaving: false,
    save: vi.fn(),
    refetch: vi.fn(),
  }),
}));

vi.mock("@/hooks/useModelMetadataFill", () => ({
  useModelMetadataFill: () => () => {},
}));

type FormProps = ComponentProps<typeof OpenCodeFormFields>;

const FormShell = ({ children }: PropsWithChildren) => {
  const form = useForm();
  return <Form {...form}>{children}</Form>;
};

const APPLY_PRESET = "modelPresets.prompt.applyPreset";

function renderDshForm(
  models: FormProps["models"],
  onModelsChange: FormProps["onModelsChange"],
) {
  const props: FormProps = {
    modelDialect: "dsh",
    npm: "@ai-sdk/openai-compatible",
    onNpmChange: vi.fn(),
    apiKey: "sk-test",
    onApiKeyChange: vi.fn(),
    category: "custom",
    shouldShowApiKeyLink: false,
    websiteUrl: "",
    baseUrl: "https://api.example.com/v1",
    onBaseUrlChange: vi.fn(),
    headers: {},
    onHeadersChange: vi.fn(),
    models,
    onModelsChange,
    extraOptions: {},
    onExtraOptionsChange: vi.fn(),
  };

  return render(
    <FormShell>
      <OpenCodeFormFields {...props} />
    </FormShell>,
  );
}

describe("OpenCodeFormFields DSH 模型预设", () => {
  beforeEach(() => {
    presetStore.presets = [
      {
        id: "preset-dsh",
        name: "DSH 深度思考",
        modelId: "deepseek-v4-*",
        contextWindow: 128000,
        maxOutputTokens: 8192,
        reasoningEffort: "high",
        extraParams: { compat: { supportsStore: false } },
      },
    ];
    presetStore.generic = {};
  });

  it("改完 DSH 模型 id 后弹出匹配预设，套用后写回思考档位、窗口与兼容项", async () => {
    const onModelsChange = vi.fn();
    renderDshForm({ "model-old": { name: "Old" } }, onModelsChange);

    const input = screen.getByPlaceholderText("Model ID");
    fireEvent.change(input, { target: { value: "deepseek-v4-pro" } });
    fireEvent.blur(input);

    const dialog = await screen.findByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: APPLY_PRESET }));

    await waitFor(() => {
      expect(onModelsChange.mock.calls.length).toBeGreaterThanOrEqual(2);
    });
    const last = onModelsChange.mock.calls.at(-1)?.[0];
    expect(last).toEqual({
      "deepseek-v4-pro": expect.objectContaining({
        limit: { context: 128000, output: 8192 },
        reasoning: true,
        reasoningEfforts: { high: "high" },
        compat: { supportsStore: false },
      }),
    });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("从模型列表的一键匹配预设弹窗套用多行思考档位并保留其他模型", async () => {
    const onModelsChange = vi.fn();
    presetStore.presets = [
      {
        id: "preset-dsh",
        name: "DSH 深度思考",
        modelId: "deepseek-v4-*",
        contextWindow: 128000,
        maxOutputTokens: 8192,
        reasoningEffort: "high",
        extraParams: { compat: { supportsStore: false } },
      },
    ];
    renderDshForm(
      {
        "deepseek-v4-pro": { name: "Pro", options: { order: ["one"] } },
        "other-model": { name: "Other" },
      },
      onModelsChange,
    );

    fireEvent.click(
      screen.getByRole("button", { name: "一键匹配预设" }),
    );
    const dialog = await screen.findByRole("dialog");
    fireEvent.click(
      within(dialog).getByRole("button", {
        name: "应用所选预设",
      }),
    );

    await waitFor(() => {
      expect(onModelsChange).toHaveBeenCalled();
    });
    expect(onModelsChange).toHaveBeenLastCalledWith({
      "deepseek-v4-pro": expect.objectContaining({
        name: "Pro",
        options: { order: ["one"] },
        limit: { context: 128000, output: 8192 },
        reasoning: true,
        reasoningEfforts: { high: "high" },
        compat: { supportsStore: false },
      }),
      "other-model": { name: "Other" },
    });
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});
