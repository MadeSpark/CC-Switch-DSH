import { describe, expect, it } from "vitest";
import {
  SETTINGS_SECTIONS,
  appPageBelongsTo,
  normalizeSettingsSection,
  sharedFeatureAppOf,
} from "@/lib/navigation";
import { MCP_APP_IDS, SKILLS_APP_IDS } from "@/config/appConfig";

describe("DeepSeek Harness navigation capabilities", () => {
  it("keeps DSH on its own app page", () => {
    expect(sharedFeatureAppOf("deepseek-harness")).toBe("deepseek-harness");
    expect(appPageBelongsTo("providers", "deepseek-harness")).toBe(true);
    expect(appPageBelongsTo("workspace", "deepseek-harness")).toBe(false);
  });

  it("把 MCP / Skills 从按应用门控改成跨应用资产中心", () => {
    // 入口移到侧栏左下角后不再有 supportsMcp/supportsSkills；
    // 能力改由 MCP_APP_IDS / SKILLS_APP_IDS 表达
    for (const app of ["deepseek-harness", "trae-cn"] as const) {
      expect(MCP_APP_IDS).toContain(app);
      expect(SKILLS_APP_IDS).toContain(app);
    }
    expect(MCP_APP_IDS).not.toContain("claude-desktop");
    expect(SKILLS_APP_IDS).not.toContain("openclaw");
  });
});

describe("DSH relay lives on the DeepSeek Harness app page, not in settings", () => {
  it("only exposes the relay page on DeepSeek Harness", () => {
    expect(appPageBelongsTo("dshRelay", "deepseek-harness")).toBe(true);
    for (const app of ["claude", "codex", "openclaw", "hermes"] as const) {
      expect(appPageBelongsTo("dshRelay", app)).toBe(false);
    }
  });

  it("no longer lists a DSH relay entry in the settings directory", () => {
    expect(SETTINGS_SECTIONS.map((section) => String(section))).not.toContain(
      "dsh",
    );
  });

  it("falls back to the local routing section for the old stored tab", () => {
    expect(normalizeSettingsSection("dsh")).toBe("routing");
  });
});
