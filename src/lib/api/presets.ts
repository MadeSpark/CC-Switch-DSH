import { invoke } from "@tauri-apps/api/core";

/** 预设种类：MCP 服务器组合 / Skill 组合 */
export type AssetPresetKind = "mcp" | "skill";

/** 与后端 `database::AssetPreset` 对应的快照 */
export interface AssetPreset {
  id: string;
  kind: AssetPresetKind;
  name: string;
  itemIds: string[];
  createdAt: number;
  updatedAt: number;
}

export interface AssetPresetInput {
  /** 省略或空串表示新建 */
  id?: string | null;
  kind: AssetPresetKind;
  name: string;
  itemIds: string[];
}

/** 单条（条目 × 应用）失败信息；`app` 为 `__preset__` 时表示条目本身已不存在 */
export interface PresetApplyFailure {
  app: string;
  message: string;
}

/** 应用预设的结果：成功条数 + 逐条失败原因 */
export interface PresetApplyReport {
  applied: number;
  failed: PresetApplyFailure[];
}

export const presetsApi = {
  async list(kind: AssetPresetKind): Promise<AssetPreset[]> {
    return await invoke("get_asset_presets", { kind });
  },

  async save(input: AssetPresetInput): Promise<AssetPreset> {
    return await invoke("save_asset_preset", { preset: input });
  },

  async remove(id: string): Promise<boolean> {
    return await invoke("delete_asset_preset", { id });
  },

  async apply(id: string, appIds: string[]): Promise<PresetApplyReport> {
    return await invoke("apply_asset_preset", { id, appIds });
  },
};
