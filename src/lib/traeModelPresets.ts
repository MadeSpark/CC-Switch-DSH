import type { TraeModelConfig } from "@/lib/api/traeCn";
import type { ModelPresetParams } from "@/lib/modelPresets";

/**
 * 把模型预设参数套到一条 Trae 自定义模型上，返回新对象（不修改入参）。
 *
 * Trae 的模型行只有上下文、最大输出和思考等级三类参数：
 * - `contextWindow` / `maxOutputTokens` 同名直传；
 * - `extraParams.reasoningEfforts`（字符串数组）整表替换思考档位；
 * - `extraParams.reasoningParameter`（字符串）写思考参数名；
 * - 预设里单独一个 `reasoningEffort` 表示「默认档位」，和 Trae 的
 *   「可选档位列表」不是一回事，这里忽略，避免把模型可选档位削成一个。
 * - Trae 没有 temperature 字段，预设里的 temperature 忽略。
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
    const efforts = extra.reasoningEfforts;
    if (Array.isArray(efforts)) {
      const levels: string[] = [];
      for (const entry of efforts) {
        if (typeof entry !== "string") continue;
        const level = entry.trim();
        if (level && !levels.includes(level)) levels.push(level);
      }
      next.reasoningEfforts = levels;
    }
    const parameter = extra.reasoningParameter;
    if (typeof parameter === "string") {
      next.reasoningParameter = parameter.trim() || null;
    }
  }

  return next;
}
