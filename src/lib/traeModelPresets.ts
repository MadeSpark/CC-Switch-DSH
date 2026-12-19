import type { TraeModelConfig } from "@/lib/api/traeCn";
import type { ModelPresetParams } from "@/lib/modelPresets";

/**
 * 把预设里的思考档位归一成 Trae 要的「值列表」。
 *
 * 预设有两种写法：
 * - 字符串数组：`["low", "high"]`，直接就是 Trae 要的档位；
 * - 档位映射：`{ low: "low", off: null }`，键是面板上的档位名、值是真正发给
 *   上游的字符串。Trae 只认字符串值（它会把这个字符串原样当作参数值发出去），
 *   所以取非空字符串值；`null` 这类表达不了的值跳过。
 *
 * 返回 `null` 表示预设没有描述档位（保持模型原样）。
 */
function collectReasoningLevels(raw: unknown): string[] | null {
  const levels: string[] = [];
  if (Array.isArray(raw)) {
    for (const entry of raw) {
      if (typeof entry !== "string") continue;
      const level = entry.trim();
      if (level && !levels.includes(level)) levels.push(level);
    }
    return levels;
  }
  if (raw && typeof raw === "object") {
    for (const value of Object.values(raw as Record<string, unknown>)) {
      if (typeof value !== "string") continue;
      const level = value.trim();
      if (level && !levels.includes(level)) levels.push(level);
    }
    return levels;
  }
  return null;
}

/**
 * 把模型预设参数套到一条 Trae 自定义模型上，返回新对象（不修改入参）。
 *
 * Trae 的模型行只有上下文、最大输出和思考等级三类参数：
 * - `contextWindow` / `maxOutputTokens` 同名直传；
 * - `extraParams.reasoningEfforts` 整表替换思考档位（数组或键值映射都支持）；
 * - `extraParams.reasoningParameter`（字符串）写思考参数名；
 * - 预设里单独一个 `reasoningEffort` 表示「默认档位」，和 Trae 的
 *   「可选档位列表」不是一回事，这里忽略，避免把模型可选档位削成一个。
 * - Trae 没有 temperature / input / compat 字段，这些预设参数忽略。
 */
export function applyPresetToTraeModel(
  model: TraeModelConfig,
  params: ModelPresetParams,
): TraeModelConfig {
  const next: TraeModelConfig = { ...model };

  if (
    typeof params.contextWindow === "number" &&
    Number.isFinite(params.contextWindow) &&
    params.contextWindow > 0
  ) {
    next.contextWindow = Math.floor(params.contextWindow);
  }
  if (
    typeof params.maxOutputTokens === "number" &&
    Number.isFinite(params.maxOutputTokens) &&
    params.maxOutputTokens > 0
  ) {
    next.maxOutputTokens = Math.floor(params.maxOutputTokens);
  }

  const extra = params.extraParams;
  if (extra && typeof extra === "object" && !Array.isArray(extra)) {
    const levels = collectReasoningLevels(extra.reasoningEfforts);
    if (levels !== null) next.reasoningEfforts = levels;
    const parameter = extra.reasoningParameter;
    if (typeof parameter === "string") {
      next.reasoningParameter = parameter.trim() || null;
    }
  }

  return next;
}
