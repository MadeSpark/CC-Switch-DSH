import { describe, expect, it } from "vitest";
import { APP_IDS_WITH } from "@/config/appSpecs";
import {
  SETTINGS_SECTIONS,
  appPageBelongsTo,
  parseView,
  sharedFeatureAppOf,
} from "@/lib/navigation";

describe("DeepSeek Harness and Trae CN navigation capabilities", () => {
  it("keeps DSH on its own app page", () => {
    expect(sharedFeatureAppOf("dsh")).toBe("dsh");
    expect(sharedFeatureAppOf("claude-desktop")).toBe("claude");
    expect(appPageBelongsTo("providers", "dsh")).toBe(true);
    expect(appPageBelongsTo("workspace", "dsh")).toBe(false);
  });

  it("把 MCP / Skills 从按应用门控改成跨应用资产中心", () => {
    // 入口在全局资产中心，能力改由 APP_IDS_WITH.mcp / skills 表达。
    for (const app of ["dsh", "trae-cn"] as const) {
      expect(APP_IDS_WITH.mcp).toContain(app);
      expect(APP_IDS_WITH.skills).toContain(app);
    }
    expect(APP_IDS_WITH.mcp).not.toContain("claude-desktop");
    expect(APP_IDS_WITH.skills).not.toContain("openclaw");
  });

  it("parses the custom-app provider view and its legacy aliases", () => {
    expect(parseView("customAppProviders")).toBe("customAppProviders");
    expect(parseView("customApps")).toBe("customApps");
    expect(parseView("openclawEnv")).toBe("openclawConfig");
    expect(parseView("dsh")).toBeNull();
  });

  it("keeps DSH relay configuration out of the settings directory", () => {
    expect(SETTINGS_SECTIONS.map((section) => String(section))).not.toContain(
      "dsh",
    );
  });
});
