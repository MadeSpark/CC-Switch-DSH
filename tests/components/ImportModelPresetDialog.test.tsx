import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { ImportModelPresetDialog } from "@/components/model-presets/ImportModelPresetDialog";
import type { ModelPreset } from "@/lib/modelPresets";
import { renderWithQueryClient } from "../utils/testQueryClient";

const { getAllMock } = vi.hoisted(() => ({ getAllMock: vi.fn() }));

vi.mock("@/lib/api", async () => {
  const actual = await vi.importActual<typeof import("@/lib/api")>("@/lib/api");
  return {
    ...actual,
    providersApi: { ...actual.providersApi, getAll: getAllMock },
  };
});

/** DSH 的供应商：models 是「模型 id → 定义」的映射，limit 里放窗口与输出上限。 */
const dshProviders = {
  "p-dsh": {
    id: "p-dsh",
    name: "pi-ai 中转",
    sortIndex: 0,
    settingsConfig: {
      models: {
        "deepseek-v4-pro": {
          name: "DeepSeek V4 Pro",
          limit: { context: 256000, output: 8192 },
          temperature: 0.7,
        },
        "glm-5.3": {
          name: "GLM-5.3",
          limit: { context: 128000, output: 4096 },
        },
      },
    },
  },
};

beforeEach(() => {
  getAllMock.mockReset();
  getAllMock.mockResolvedValue(dshProviders);
});

describe("ImportModelPresetDialog", () => {
  it("按供应商模型行生成预设，并把 limit 摊成 contextWindow / maxOutputTokens", async () => {
    const onImport = vi.fn();

    renderWithQueryClient(
      <ImportModelPresetDialog
        open
        existing={[]}
        onCancel={() => {}}
        onImport={onImport}
      />,
    );

    const row = await screen.findByText("deepseek-v4-pro");
    fireEvent.click(row);
    fireEvent.click(screen.getByRole("button", { name: "导入" }));

    await waitFor(() => expect(onImport).toHaveBeenCalledTimes(1));
    const presets = onImport.mock.calls[0][0] as ModelPreset[];
    expect(presets).toHaveLength(1);
    expect(presets[0]).toMatchObject({
      name: "deepseek-v4-pro",
      modelId: "deepseek-v4-pro",
      contextWindow: 256000,
      maxOutputTokens: 8192,
      temperature: 0.7,
    });
    // limit 本身不该留在额外参数里（已经摊平）
    expect(presets[0].extraParams?.limit).toBeUndefined();
  });

  it("已有同模式预设的模型不能重复导入", async () => {
    renderWithQueryClient(
      <ImportModelPresetDialog
        open
        existing={[
          { id: "p1", name: "已有", modelId: "deepseek-v4-pro" },
        ]}
        onCancel={() => {}}
        onImport={() => {}}
      />,
    );

    const row = await screen.findByText("deepseek-v4-pro");
    const checkbox = row.parentElement?.querySelector(
      'input[type="checkbox"]',
    ) as HTMLInputElement | null;
    expect(checkbox?.disabled).toBe(true);
    expect(screen.getByText("已有预设")).toBeTruthy();
  });

  it("没有任何模型时给出提示，且导入按钮不可点", async () => {
    getAllMock.mockResolvedValue({});
    renderWithQueryClient(
      <ImportModelPresetDialog
        open
        existing={[]}
        onCancel={() => {}}
        onImport={() => {}}
      />,
    );

    expect(
      await screen.findByText("这个应用下没有可导入的模型。"),
    ).toBeTruthy();
    const confirm = screen.getByRole("button", {
      name: "导入",
    }) as HTMLButtonElement;
    expect(confirm.disabled).toBe(true);
  });
});
