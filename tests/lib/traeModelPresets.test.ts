import { describe, expect, it } from "vitest";
import { applyPresetToTraeModel } from "@/lib/traeModelPresets";
import type { TraeModelConfig } from "@/lib/api/traeCn";

const base: TraeModelConfig = {
  id: "deepseek-v4-pro",
  name: "DeepSeek V4 Pro",
  contextWindow: 1000,
  maxOutputTokens: 200,
  reasoningParameter: "reasoning_effort",
  reasoningEfforts: ["low", "high"],
};

describe("applyPresetToTraeModel", () => {
  it("maps context and max output and replaces reasoning levels", () => {
    const next = applyPresetToTraeModel(base, {
      contextWindow: 131072,
      maxOutputTokens: 8192,
      extraParams: {
        reasoningEfforts: ["medium", "high", " medium ", 3, ""],
        reasoningParameter: "output_config.effort",
      },
    });

    expect(next).not.toBe(base);
    expect(base.contextWindow).toBe(1000);
    expect(next).toMatchObject({
      id: "deepseek-v4-pro",
      name: "DeepSeek V4 Pro",
      contextWindow: 131072,
      maxOutputTokens: 8192,
      reasoningParameter: "output_config.effort",
      reasoningEfforts: ["medium", "high"],
    });
  });

  it("ignores temperature and a single reasoningEffort", () => {
    const next = applyPresetToTraeModel(base, {
      temperature: 0.2,
      reasoningEffort: "max",
    });

    expect(next.contextWindow).toBe(1000);
    expect(next.maxOutputTokens).toBe(200);
    expect(next.reasoningEfforts).toEqual(["low", "high"]);
    expect(next.reasoningParameter).toBe("reasoning_effort");
    expect(next).not.toHaveProperty("temperature");
  });

  it("reads the level map shape that presets actually store", () => {
    const next = applyPresetToTraeModel(base, {
      contextWindow: 256000,
      maxOutputTokens: 128000,
      extraParams: {
        input: ["text", "image"],
        reasoningEfforts: { off: null, low: "low", high: "high", max: "max" },
      },
    });

    expect(next.contextWindow).toBe(256000);
    expect(next.maxOutputTokens).toBe(128000);
    // null 值表达不了，跳过；其余按预设顺序去重。
    expect(next.reasoningEfforts).toEqual(["low", "high", "max"]);
    expect(next.reasoningParameter).toBe("reasoning_effort");
  });

  it("keeps levels untouched when the preset does not describe any", () => {
    const next = applyPresetToTraeModel(base, {
      contextWindow: 64000,
      extraParams: { input: ["text"] },
    });

    expect(next.contextWindow).toBe(64000);
    expect(next.reasoningEfforts).toEqual(["low", "high"]);
  });

  it("clears the reasoning parameter when the preset asks for an empty one", () => {
    const next = applyPresetToTraeModel(base, {
      extraParams: { reasoningParameter: "  " },
    });

    expect(next.reasoningParameter).toBeNull();
  });
});
