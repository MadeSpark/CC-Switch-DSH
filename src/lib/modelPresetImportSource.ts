import type { Provider } from "@/types";
import type { ModelPresetField } from "@/lib/modelPresetFields";
import { getModelPresetFields } from "@/lib/modelPresetFields";

/**
 * 从已配置的供应商里挑出可以变成模型预设的模型。
 *
 * 新树里各应用的模型落在不同的位置，这里只读取能被可靠解析的部分：
 * - `settingsConfig.models` 是对象（DSH / pi 的原生格式，键是模型 id，值是定义）
 * - `settingsConfig.models` 是数组（每项自带 id / model）
 * - `settingsConfig.env` 里形如 `*_MODEL` 的字符串（Claude 系，只有一个模型 id）
 *
 * 解析出来的参数统一成预设字段：`limit.context` → `contextWindow`，
 * `limit.output` → `maxTokens`，其余字段原样保留。
 */
export interface ImportableModel {
  /** 来源应用（用于分组显示）。 */
  appId: string;
  providerId: string;
  providerName: string;
  /** 模型 id：预设的匹配模式与默认名字都取它。 */
  modelId: string;
  /** 已经归一化过的模型定义。 */
  model: Record<string, unknown>;
  fields: ModelPresetField[];
}

const CONNECTION_KEYS = new Set(["baseurl", "apikey", "api_key", "token"]);

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/** 把 pi-ai 的 `limit: { context, output }` 摊成预设认得的字段。 */
function normalizeModelDef(raw: Record<string, unknown>): Record<string, unknown> {
  const next: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(raw)) {
    if (CONNECTION_KEYS.has(key.toLowerCase())) continue;
    next[key] = value;
  }
  const limit = raw.limit;
  if (isRecord(limit)) {
    if (typeof limit.context === "number" && next.contextWindow === undefined) {
      next.contextWindow = limit.context;
    }
    if (typeof limit.output === "number" && next.maxTokens === undefined) {
      next.maxTokens = limit.output;
    }
    delete next.limit;
  }
  return next;
}

function modelsFromObject(models: Record<string, unknown>): Array<{
  modelId: string;
  model: Record<string, unknown>;
}> {
  const out: Array<{ modelId: string; model: Record<string, unknown> }> = [];
  for (const [modelId, def] of Object.entries(models)) {
    if (!modelId.trim()) continue;
    out.push({
      modelId: modelId.trim(),
      model: isRecord(def) ? normalizeModelDef(def) : {},
    });
  }
  return out;
}

function modelsFromArray(models: unknown[]): Array<{
  modelId: string;
  model: Record<string, unknown>;
}> {
  const out: Array<{ modelId: string; model: Record<string, unknown> }> = [];
  for (const entry of models) {
    if (typeof entry === "string" && entry.trim()) {
      out.push({ modelId: entry.trim(), model: {} });
      continue;
    }
    if (!isRecord(entry)) continue;
    const id =
      typeof entry.id === "string"
        ? entry.id
        : typeof entry.model === "string"
          ? entry.model
          : "";
    if (!id.trim()) continue;
    out.push({ modelId: id.trim(), model: normalizeModelDef(entry) });
  }
  return out;
}

function modelsFromEnv(env: Record<string, unknown>): Array<{
  modelId: string;
  model: Record<string, unknown>;
}> {
  const seen = new Set<string>();
  const out: Array<{ modelId: string; model: Record<string, unknown> }> = [];
  for (const [key, value] of Object.entries(env)) {
    if (!/_MODEL$/.test(key)) continue;
    if (typeof value !== "string") continue;
    const id = value.trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    out.push({ modelId: id, model: {} });
  }
  return out;
}

/**
 * 收集一个应用下所有供应商能提供的模型。
 * 顺序按 provider 的 sortIndex / 名称稳定排列，方便在对话框里逐条勾选。
 */
export function collectImportableModels(
  appId: string,
  providers: Record<string, Provider> | undefined,
): ImportableModel[] {
  if (!providers) return [];
  const list = Object.entries(providers).sort(([, a], [, b]) => {
    const sa = a.sortIndex ?? Number.MAX_SAFE_INTEGER;
    const sb = b.sortIndex ?? Number.MAX_SAFE_INTEGER;
    if (sa !== sb) return sa - sb;
    return (a.name ?? "").localeCompare(b.name ?? "");
  });

  const out: ImportableModel[] = [];
  for (const [providerId, provider] of list) {
    const config = isRecord(provider.settingsConfig)
      ? provider.settingsConfig
      : {};
    const candidates = new Map<string, Record<string, unknown>>();

    const models = config.models;
    const parsed = isRecord(models)
      ? modelsFromObject(models)
      : Array.isArray(models)
        ? modelsFromArray(models)
        : [];
    for (const item of parsed) {
      candidates.set(item.modelId, item.model);
    }

    const env = config.env;
    if (isRecord(env)) {
      for (const item of modelsFromEnv(env)) {
        if (!candidates.has(item.modelId)) candidates.set(item.modelId, item.model);
      }
    }

    for (const [modelId, model] of candidates) {
      const fields = getModelPresetFields(model);
      out.push({
        appId,
        providerId,
        providerName: provider.name ?? providerId,
        modelId,
        model,
        fields,
      });
    }
  }
  return out;
}
