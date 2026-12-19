import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { ModelPresetsTransferActions } from "@/components/model-presets/ModelPresetsTransferActions";
import { SelectiveConfigSection } from "@/components/settings/selective-config/SelectiveConfigSection";
import type { SelectiveCatalog } from "@/lib/api/selectiveConfig";
import { renderWithQueryClient } from "../utils/testQueryClient";

const { api, toastSuccess, toastError } = vi.hoisted(() => ({
  api: {
    getCatalog: vi.fn(),
    saveDialog: vi.fn(),
    openDialog: vi.fn(),
    exportConfig: vi.fn(),
    readImportFile: vi.fn(),
    importConfig: vi.fn(),
  },
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock("@/lib/api/selectiveConfig", () => ({
  getSelectiveExportCatalog: api.getCatalog,
  saveJsonFileDialog: api.saveDialog,
  openJsonFileDialog: api.openDialog,
  exportSelectiveConfig: api.exportConfig,
  readSelectiveImportFile: api.readImportFile,
  importSelectiveConfig: api.importConfig,
}));

vi.mock("@/lib/toast", () => ({
  toast: { success: toastSuccess, error: toastError },
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: { defaultValue?: string }) =>
      options?.defaultValue ?? key,
  }),
}));

const fullCatalog: SelectiveCatalog = {
  providers: [
    {
      appType: "claude",
      items: [{ id: "claude-official", name: "Claude Official" }],
    },
    {
      appType: "codex",
      items: [{ id: "codex-main", name: "Codex Main" }],
    },
  ],
  customApps: [{ id: "custom-mine", name: "My Custom App", providers: [] }],
  modelPricing: [{ id: "priced-model", name: "Priced Model" }],
  modelPresets: [
    { id: "preset-deepseek", name: "DeepSeek Preset", detail: "deepseek-v4" },
    { id: "preset-gpt", name: "GPT Preset", detail: "gpt-5" },
  ],
  hasGenericPreset: true,
};

const exportSelection = {
  providers: {},
  customApps: [],
  modelPricing: [],
  modelPresets: ["preset-deepseek", "preset-gpt"],
  genericPreset: true,
};

beforeEach(() => {
  vi.clearAllMocks();
  api.getCatalog.mockResolvedValue(fullCatalog);
  api.saveDialog.mockResolvedValue("C:/exports/selection.json");
  api.exportConfig.mockResolvedValue({
    filePath: "C:/exports/selection.json",
    total: 7,
  });
  api.openDialog.mockResolvedValue("C:/imports/selection.json");
  api.readImportFile.mockResolvedValue({ catalog: fullCatalog });
  api.importConfig.mockResolvedValue({
    sections: [
      {
        section: "modelPresets",
        added: 2,
        overwritten: 0,
        skipped: 0,
        renamed: 0,
      },
    ],
    backupId: "backup-1",
  });
});

describe("selective config provider selection", () => {
  it("allows choosing an agent's providers before exporting", async () => {
    renderWithQueryClient(<SelectiveConfigSection />);

    fireEvent.click(
      screen.getByRole("button", {
        name: "settings.selectiveConfig.exportButton",
      }),
    );

    const claudeGroup = await screen.findByRole("checkbox", {
      name: "Claude Code",
    });
    await waitFor(() => expect(api.getCatalog).toHaveBeenCalledTimes(1));
    expect(screen.getByRole("checkbox", { name: "Codex" })).toBeTruthy();
    fireEvent.click(claudeGroup);

    const exportButtons = screen.getAllByRole("button", {
      name: "settings.selectiveConfig.exportButton",
    });
    fireEvent.click(exportButtons[exportButtons.length - 1]);

    await waitFor(() => expect(api.exportConfig).toHaveBeenCalledTimes(1));
    expect(api.exportConfig.mock.calls[0][0]).toBe("C:/exports/selection.json");
    expect(api.exportConfig.mock.calls[0][1]).toEqual({
      // 关闭 Claude Code 整组后该应用保留空选区，后端只导出有勾选项的供应商。
      providers: { claude: [], codex: ["codex-main"] },
      customApps: ["custom-mine"],
      modelPricing: ["priced-model"],
      modelPresets: ["preset-deepseek", "preset-gpt"],
      genericPreset: true,
    });
  });

  it("imports selected providers from a config file", async () => {
    renderWithQueryClient(<SelectiveConfigSection />);

    fireEvent.click(
      screen.getByRole("button", {
        name: "settings.selectiveConfig.importButton",
      }),
    );

    const claudeGroup = await screen.findByRole("checkbox", {
      name: "Claude Code",
    });
    expect(api.openDialog).toHaveBeenCalledTimes(1);
    expect(api.readImportFile).toHaveBeenCalledWith(
      "C:/imports/selection.json",
    );
    expect(screen.getByRole("checkbox", { name: "Codex" })).toBeTruthy();
    fireEvent.click(claudeGroup);

    const importButtons = screen.getAllByRole("button", {
      name: "settings.selectiveConfig.importButton",
    });
    fireEvent.click(importButtons[importButtons.length - 1]);

    await waitFor(() => expect(api.importConfig).toHaveBeenCalledTimes(1));
    expect(api.importConfig).toHaveBeenCalledWith(
      "C:/imports/selection.json",
      {
        providers: { claude: [], codex: ["codex-main"] },
        customApps: ["custom-mine"],
        modelPricing: ["priced-model"],
        modelPresets: ["preset-deepseek", "preset-gpt"],
        genericPreset: true,
      },
      "append",
    );
  });
});

describe("model preset file transfer", () => {
  it("exports only presets and the generic parameter template", async () => {
    api.saveDialog.mockResolvedValue("C:/exports/presets.json");
    api.exportConfig.mockResolvedValue({
      filePath: "C:/exports/presets.json",
      total: 3,
    });
    renderWithQueryClient(<ModelPresetsTransferActions />);

    fireEvent.click(screen.getByRole("button", { name: "导出预设" }));

    fireEvent.click(await screen.findByRole("button", { name: "导出" }));

    await waitFor(() => expect(api.exportConfig).toHaveBeenCalledTimes(1));
    expect(api.saveDialog.mock.calls[0][0]).toMatch(
      /^cc-switch-model-presets-\d{8}-\d{4}\.json$/,
    );
    expect(api.exportConfig).toHaveBeenCalledWith(
      "C:/exports/presets.json",
      exportSelection,
    );
    expect(toastSuccess).toHaveBeenCalledWith("模型预设已导出");
  });

  it("imports only selected presets and generic template from a config file", async () => {
    renderWithQueryClient(<ModelPresetsTransferActions />);

    fireEvent.click(screen.getByRole("button", { name: "导入预设文件" }));

    expect(await screen.findByText("导入模型预设")).toBeTruthy();
    expect(screen.queryByRole("checkbox", { name: "Claude Code" })).toBeNull();
    expect(screen.queryByRole("checkbox", { name: "Codex" })).toBeNull();
    expect(
      screen.queryByRole("checkbox", { name: "My Custom App" }),
    ).toBeNull();
    expect(
      screen.queryByRole("checkbox", {
        name: "settings.selectiveConfig.groupModelPricing",
      }),
    ).toBeNull();
    expect(
      screen.getByRole("checkbox", {
        name: "settings.selectiveConfig.groupModelPresets",
      }),
    ).toBeTruthy();
    expect(
      screen.getByRole("checkbox", {
        name: "settings.selectiveConfig.groupGenericPreset",
      }),
    ).toBeTruthy();

    fireEvent.click(
      screen.getByRole("button", { name: "modelPresets.importConfirm" }),
    );

    await waitFor(() => expect(api.importConfig).toHaveBeenCalledTimes(1));
    expect(api.importConfig).toHaveBeenCalledWith(
      "C:/imports/selection.json",
      exportSelection,
      "append",
    );
  });
});
