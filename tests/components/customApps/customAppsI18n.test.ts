import { describe, expect, it } from "vitest";
import de from "@/i18n/locales/de.json";
import en from "@/i18n/locales/en.json";
import ja from "@/i18n/locales/ja.json";
import ko from "@/i18n/locales/ko.json";
import ru from "@/i18n/locales/ru.json";
import tr from "@/i18n/locales/tr.json";
import zhTW from "@/i18n/locales/zh-TW.json";
import zh from "@/i18n/locales/zh.json";
import { isAppPage, parseView } from "@/lib/navigation";

/** 新树支持的全部八种语言。 */
const locales = {
  zh,
  "zh-TW": zhTW,
  en,
  ja,
  ko,
  ru,
  tr,
  de,
} as unknown as Record<string, typeof zh>;

/** customApps 命名空间要求全语言键结构一致（键集合相同）。 */
function collectKeys(obj: unknown, prefix = ""): string[] {
  if (typeof obj !== "object" || obj === null) return [prefix];
  return Object.entries(obj).flatMap(([key, value]) =>
    collectKeys(value, prefix ? `${prefix}.${key}` : key),
  );
}

describe("customApps i18n 键完整性", () => {
  it("八种语言都有 customApps 命名空间和页面标题", () => {
    for (const [name, data] of Object.entries(locales)) {
      expect(data.customApps, name).toBeDefined();
      expect(data.customApps.title, name).toBeTruthy();
    }
  });

  it("八种语言的 customApps 键结构与 zh 完全一致", () => {
    const zhKeys = collectKeys(zh.customApps).sort();
    for (const [name, data] of Object.entries(locales)) {
      expect(collectKeys(data.customApps).sort(), name).toEqual(zhKeys);
    }
  });

  it("侧栏导航用的 customApps.title 在八语言里都是非空字符串", () => {
    // Sidebar 用 t("customApps.title", { defaultValue: "自定义应用" }) 取导航文案
    for (const [name, data] of Object.entries(locales)) {
      expect(typeof data.customApps.title, name).toBe("string");
      expect(data.customApps.title.length, name).toBeGreaterThan(0);
    }
  });
});

describe("customApps 导航注册", () => {
  it("customApps 是合法的 GlobalPage", () => {
    expect(parseView("customApps")).toBe("customApps");
    expect(isAppPage("customApps")).toBe(false);
  });
});
