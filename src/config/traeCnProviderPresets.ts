import type { PresetEntry } from "@/components/providers/forms/ProviderPresetSelector";
import { opencodeProviderPresets } from "./opencodeProviderPresets";
import type { OpenCodeProviderPreset } from "./opencodeProviderPresets";
import type { TraeModelConfig } from "@/lib/api/traeCn";

/**
 * Trae 的自定义模型走 OpenAI Chat Completions，所以预置目录直接复用 OpenCode 的
 * `@ai-sdk/openai-compatible` 那批（DeepSeek / Kimi / GLM / 硅基流动…）：它们本来
 * 就带 baseURL、模型清单和上下文/输出上限，正好是 Trae 表单要填的字段。
 *
 * 官方登录类预设（`category: "official"`）没有可直接填的 API Key，Trae 也用不上，
 * 这里直接过滤掉；剩下的一律按 OpenCode 预设的显示名与图标展示。
 */
const OPENAI_COMPATIBLE_NPM = "@ai-sdk/openai-compatible";

function isTraePreset(preset: OpenCodeProviderPreset): boolean {
  const config = preset.settingsConfig;
  if (!config || config.npm !== OPENAI_COMPATIBLE_NPM) return false;
  if (preset.category === "official") return false;
  return Boolean(config.options?.baseURL);
}

/** 第 1 步（选预设）的条目；id 按过滤后的下标编号，和 Codex 的 `codex-<i>` 一致。 */
export const traeCnPresetEntries: PresetEntry[] = opencodeProviderPresets
  .filter(isTraePreset)
  .map((preset, index) => ({ id: `trae-${index}`, preset }));

/** 按 id 取回预设；找不到（比如手填的自訂設定）返回 undefined。 */
export function findTraeCnPreset(presetId: string): OpenCodeProviderPreset | undefined {
  const entry = traeCnPresetEntries.find((item) => item.id === presetId);
  return entry?.preset as OpenCodeProviderPreset | undefined;
}

/**
 * 把预设摊成 Trae 供应商草稿：名称、官网、请求地址、模型清单一次填好。
 * API Key 永远留空（预设里那串是占位），供应商 ID 由调用方按名字生成，
 * 所以这里不返回 id。
 */
export function traeCnPresetDraft(preset: OpenCodeProviderPreset): {
  name: string;
  websiteUrl: string;
  baseUrl: string;
  defaultModel: string;
  models: TraeModelConfig[];
} {
  const config = preset.settingsConfig;
  const models: TraeModelConfig[] = Object.entries(config.models ?? {}).map(
    ([modelId, model]) => ({
      id: modelId,
      name: model.name ?? modelId,
      contextWindow: model.limit?.context ?? null,
      maxOutputTokens: model.limit?.output ?? null,
      reasoningParameter: "reasoning_effort",
      // 思考档位不同平台给的枚举不一样，预设不替用户猜：留空＝不向 Trae 声明。
      reasoningEfforts: [],
    }),
  );

  return {
    name: preset.name,
    websiteUrl: preset.websiteUrl ?? "",
    baseUrl: config.options?.baseURL ?? "",
    defaultModel: models[0]?.id ?? "",
    models,
  };
}
