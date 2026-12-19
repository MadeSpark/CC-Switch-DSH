import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { CHECKBOX_CLASS, V7Dialog } from "@/components/mcp/formBits";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogTitle } from "@/components/ui/dialog";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { providersApi } from "@/lib/api";
import { APP_SPECS } from "@/config/appSpecs";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import type { AppId } from "@/lib/api/types";
import { collectImportableModels } from "@/lib/modelPresetImportSource";
import { modelFieldsToPresetParams } from "@/lib/modelPresetFields";
import { normalizeModelPattern, uniquePresetId, type ModelPreset } from "@/lib/modelPresets";
import { cn } from "@/lib/utils";

interface ImportModelPresetDialogProps {
  open: boolean;
  existing: readonly ModelPreset[];
  onCancel: () => void;
  onImport: (presets: ModelPreset[]) => void;
}

/**
 * 「从已配置供应商导入」模型预设。
 *
 * 只读取供应商配置里真实存在的模型：勾选模型 → 按模型 id 建预设（模式与名字都用 id）→
 * 把模型行上能复用的参数（上下文窗口、输出上限、温度、推理档位、兼容开关等）一并带过去。
 * 已经存在同模式预设的模型会被标灰，避免重复导入。
 */
export function ImportModelPresetDialog({
  open,
  existing,
  onCancel,
  onImport,
}: ImportModelPresetDialogProps) {
  const { t } = useTranslation();
  const [appId, setAppId] = useState<AppId>("dsh");
  const [selected, setSelected] = useState<Set<string>>(() => new Set());

  const apps = useMemo(
    () =>
      (Object.keys(APP_SPECS) as AppId[]).map((id) => ({
        id,
        name: APP_DISPLAY_NAME[id] ?? id,
      })),
    [],
  );

  const { data: providers, isLoading } = useQuery({
    queryKey: ["import-preset-providers", appId],
    queryFn: () => providersApi.getAll(appId),
    enabled: open && appId.length > 0,
  });

  const models = useMemo(
    () => collectImportableModels(appId, providers),
    [appId, providers],
  );

  const existingPatterns = useMemo(
    () =>
      new Set(existing.map((preset) => normalizeModelPattern(preset.modelId))),
    [existing],
  );

  const key = (providerId: string, modelId: string) => providerId + "::" + modelId;
  const isTaken = (modelId: string) =>
    existingPatterns.has(normalizeModelPattern(modelId));

  const toggle = (id: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const selectedModels = models.filter((model) =>
    selected.has(key(model.providerId, model.modelId)),
  );

  const confirm = () => {
    const presets: ModelPreset[] = selectedModels.map((model) => {
      const params = modelFieldsToPresetParams(model.model, model.fields.map((f) => f.key));
      return {
        id: uniquePresetId(),
        name: model.modelId,
        modelId: model.modelId,
        ...params,
      };
    });
    onImport(presets);
    setSelected(new Set());
  };

  const grouped = useMemo(() => {
    const map = new Map<string, typeof models>();
    for (const model of models) {
      const list = map.get(model.providerName) ?? [];
      list.push(model);
      map.set(model.providerName, list);
    }
    return [...map.entries()];
  }, [models]);

  return (
    <V7Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) onCancel();
      }}
      className="w-[min(760px,92vw)]"
    >
      <div className="flex flex-col gap-1 pb-2">
        <DialogTitle>{t("modelPresets.importTitle", { defaultValue: "从已配置供应商导入" })}</DialogTitle>
        <DialogDescription>
          {t("modelPresets.importHelp", {
            defaultValue:
              "选应用 → 勾选模型 → 按模型 id 生成预设；模型在表里不可能重名，但已有同模式预设的会被标灰。",
          })}
        </DialogDescription>
      </div>

      <div className="flex items-center gap-3 pb-3">
        <span className="text-body text-fg-2">
          {t("modelPresets.importApp", { defaultValue: "应用" })}
        </span>
        <Select value={appId} onValueChange={(next) => { setAppId(next as AppId); setSelected(new Set()); }}>
          <SelectTrigger className="h-8 w-56 text-body" aria-label={t("modelPresets.importApp", { defaultValue: "应用" })}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {apps.map((app) => (
              <SelectItem key={app.id} value={app.id}>
                {app.name}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>

      <div className="max-h-[50vh] min-h-24 overflow-y-auto rounded-md border border-border">
        {isLoading ? (
          <p className="px-3 py-6 text-center text-body text-fg-3">
            {t("modelPresets.importLoading", { defaultValue: "读取供应商模型…" })}
          </p>
        ) : models.length === 0 ? (
          <p className="px-3 py-6 text-center text-body text-fg-3">
            {t("modelPresets.importEmpty", { defaultValue: "这个应用下没有可导入的模型。" })}
          </p>
        ) : (
          grouped.map(([providerName, list]) => (
            <div key={providerName} className="border-b border-border last:border-b-0">
              <p className="bg-subtle px-3 py-1.5 text-caption text-fg-3">{providerName}</p>
              {list.map((model) => {
                const id = key(model.providerId, model.modelId);
                const taken = isTaken(model.modelId);
                const checked = selected.has(id);
                return (
                  <label
                    key={id}
                    className={cn(
                      "flex cursor-pointer items-center gap-2 px-3 py-1.5 text-body hover:bg-subtle",
                      taken && "cursor-not-allowed opacity-50",
                    )}
                  >
                    <input
                      type="checkbox"
                      className={CHECKBOX_CLASS}
                      checked={checked}
                      disabled={taken}
                      onChange={() => toggle(id)}
                    />
                    <span className="min-w-0 flex-1 truncate">{model.modelId}</span>
                    <span className="shrink-0 text-caption text-fg-3">
                      {taken
                        ? t("modelPresets.importTaken", { defaultValue: "已有预设" })
                        : model.fields.length > 0
                          ? t("modelPresets.importFields", {
                              count: model.fields.length,
                              defaultValue: "{{count}} 项参数",
                            })
                          : t("modelPresets.importNoParams", { defaultValue: "仅名称" })}
                    </span>
                  </label>
                );
              })}
            </div>
          ))
        )}
      </div>

      <div className="flex items-center justify-between gap-3 pt-3">
        <span className="text-body text-fg-3">
          {t("modelPresets.importSelected", {
            count: selectedModels.length,
            defaultValue: "已选 {{count}} 个",
          })}
        </span>
        <div className="flex gap-2">
          <Button variant="neutral" size="regular" onClick={onCancel}>
            {t("common.cancel", { defaultValue: "取消" })}
          </Button>
          <Button
            variant="solid"
            size="regular"
            disabled={selectedModels.length === 0}
            onClick={confirm}
          >
            {t("modelPresets.importConfirm", { defaultValue: "导入" })}
          </Button>
        </div>
      </div>
    </V7Dialog>
  );
}
