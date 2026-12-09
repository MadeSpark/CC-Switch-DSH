import * as React from "react";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Layers, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { cn } from "@/lib/utils";
import {
  presetsApi,
  type AssetPreset,
  type AssetPresetKind,
  type PresetApplyReport,
} from "@/lib/api/presets";
import {
  CHECKBOX_CLASS,
  FIELD_CLASS,
  V7ConfirmDialog,
  V7Dialog,
} from "@/components/mcp/formBits";
import { DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { showUndoToast } from "@/components/mcp/AppMatrix";

/** 参与预设的条目：`enabled` 是当前开着这个条目的应用 id 列表 */
export interface PresetItem {
  id: string;
  name: string;
  enabled: readonly string[];
}

interface AssetPresetBarProps {
  kind: AssetPresetKind;
  items: readonly PresetItem[];
  /** 可分配的应用（顺序即展示顺序） */
  appIds: readonly string[];
  /** 应用显示名 */
  appLabel: (appId: string) => string;
  /** 单条（条目 × 应用）开关；应用预设后撤销要靠它回滚 */
  onToggleApp: (
    itemId: string,
    appId: string,
    enabled: boolean,
  ) => Promise<unknown>;
  /** 预设应用成功后让宿主面板重新取数 */
  onApplied?: () => void | Promise<void>;
  className?: string;
}

const QUERY_KEY = (kind: AssetPresetKind) => ["asset-presets", kind] as const;

/**
 * MCP / Skills 面板顶部的「组合预设」条。
 *
 * 预设 = kind + 名称 + item_ids 快照：保存时从一个应用当前的开启状态取快照，
 * 应用时把这些条目逐个开给选中的应用。只做「打开」，不关任何东西。
 */
export function AssetPresetBar({
  kind,
  items,
  appIds,
  appLabel,
  onToggleApp,
  onApplied,
  className,
}: AssetPresetBarProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data: presets = [] } = useQuery({
    queryKey: QUERY_KEY(kind),
    queryFn: () => presetsApi.list(kind),
    staleTime: 15_000,
  });

  const [selectedId, setSelectedId] = React.useState<string>("");
  const [saveOpen, setSaveOpen] = React.useState(false);
  const [applyOpen, setApplyOpen] = React.useState(false);
  const [deleteOpen, setDeleteOpen] = React.useState(false);
  const [pending, setPending] = React.useState(false);

  const [draftName, setDraftName] = React.useState("");
  const [sourceApp, setSourceApp] = React.useState<string>(appIds[0] ?? "");
  const [targets, setTargets] = React.useState<string[]>([]);
  const [error, setError] = React.useState<string>("");

  const selected = presets.find((preset) => preset.id === selectedId) ?? null;

  // 列表变了（新建/删除）之后修正选中项
  React.useEffect(() => {
    if (selectedId && !presets.some((preset) => preset.id === selectedId)) {
      setSelectedId(presets[0]?.id ?? "");
    }
  }, [presets, selectedId]);

  const snapshotIds = React.useMemo(
    () =>
      items
        .filter((item) => item.enabled.includes(sourceApp))
        .map((item) => item.id),
    [items, sourceApp],
  );

  const refreshPresets = React.useCallback(async () => {
    await queryClient.invalidateQueries({ queryKey: QUERY_KEY(kind) });
  }, [queryClient, kind]);

  const openSave = () => {
    const firstWithItems = appIds.find((app) =>
      items.some((item) => item.enabled.includes(app)),
    );
    setSourceApp(firstWithItems ?? appIds[0] ?? "");
    setDraftName(selected ? `${selected.name}` : "");
    setError("");
    setSaveOpen(true);
  };

  const handleSave = async () => {
    const name = draftName.trim();
    if (!name) {
      setError(t("assetPresets.nameLabel"));
      return;
    }
    setPending(true);
    try {
      const saved = await presetsApi.save({
        id: null,
        kind,
        name,
        itemIds: snapshotIds,
      });
      await refreshPresets();
      setSelectedId(saved.id);
      setSaveOpen(false);
      toast.success(t("assetPresets.saved"));
    } catch (err) {
      setError(extractErrorMessage(err));
    } finally {
      setPending(false);
    }
  };

  const openApply = () => {
    setTargets(selected ? [...new Set(appsOf(selected, items, appIds))] : []);
    setError("");
    setApplyOpen(true);
  };

  const handleApply = async () => {
    if (!selected) return;
    if (targets.length === 0) {
      setError(t("assetPresets.noTargets"));
      return;
    }
    setPending(true);
    try {
      // 撤销快照：记下这些条目在目标应用上的原状态，只回滚「原本是关的」那些。
      const before = items
        .filter((item) => selected.itemIds.includes(item.id))
        .flatMap((item) =>
          targets
            .filter((app) => !item.enabled.includes(app))
            .map((app) => ({ itemId: item.id, app })),
        );
      const report: PresetApplyReport = await presetsApi.apply(
        selected.id,
        targets,
      );
      await onApplied?.();
      setApplyOpen(false);
      announce(report, before);
    } catch (err) {
      setError(extractErrorMessage(err));
    } finally {
      setPending(false);
    }
  };

  const announce = (
    report: PresetApplyReport,
    before: Array<{ itemId: string; app: string }>,
  ) => {
    const undo = async () => {
      for (const pair of before) {
        try {
          await onToggleApp(pair.itemId, pair.app, false);
        } catch {
          // 撤销是尽力而为：个别条目已被删除时不必打断其余回滚
        }
      }
      await onApplied?.();
      toast.success(t("assetPresets.undoDone"));
    };

    if (report.failed.length === 0) {
      showUndoToast(
        t("assetPresets.appliedOk", { n: report.applied }),
        t("assetPresets.undo"),
        () => void undo(),
      );
      return;
    }
    const first = report.failed[0];
    toast.warning(
      t("assetPresets.appliedPartial", {
        applied: report.applied,
        failed: report.failed.length,
      }) + ` - ${first.app}: ${first.message}`,
      { closeButton: true },
    );
  };

  const handleDelete = async () => {
    if (!selected) return;
    setPending(true);
    try {
      await presetsApi.remove(selected.id);
      await refreshPresets();
      setDeleteOpen(false);
      toast.success(t("assetPresets.deleted"));
    } catch (err) {
      setError(extractErrorMessage(err));
    } finally {
      setPending(false);
    }
  };

  const toggleTarget = (app: string) => {
    setError("");
    setTargets((current) =>
      current.includes(app)
        ? current.filter((value) => value !== app)
        : [...current, app],
    );
  };

  return (
    <div
      className={cn(
        "flex flex-wrap items-center gap-2 rounded-card border border-border bg-surface px-3 py-2",
        className,
      )}
    >
      <span className="flex items-center gap-1.5 text-caption font-medium text-fg-2">
        <Layers className="h-3.5 w-3.5" aria-hidden />
        {t("assetPresets.title")}
      </span>

      <select
        className={cn(FIELD_CLASS, "h-7 min-w-[160px] max-w-[240px] flex-1")}
        value={selectedId}
        onChange={(event) => setSelectedId(event.target.value)}
        aria-label={t("assetPresets.title")}
      >
        <option value="">
          {presets.length === 0 ? t("assetPresets.empty") : "--"}
        </option>
        {presets.map((preset) => (
          <option key={preset.id} value={preset.id}>
            {preset.name} ({preset.itemIds.length})
          </option>
        ))}
      </select>

      <Button
        type="button"
        variant="neutral"
        size="compact"
        disabled={!selected}
        onClick={openApply}
      >
        {t("assetPresets.apply")}
      </Button>
      <Button type="button" variant="neutral" size="compact" onClick={openSave}>
        {t("assetPresets.saveAs")}
      </Button>
      <Button
        type="button"
        variant="quiet"
        size="icon-compact"
        disabled={!selected}
        aria-label={t("assetPresets.delete")}
        onClick={() => setDeleteOpen(true)}
      >
        <Trash2 className="h-3.5 w-3.5" aria-hidden />
      </Button>

      <V7Dialog
        open={saveOpen}
        onOpenChange={(next) => {
          if (!next && !pending) setSaveOpen(false);
        }}
        width={440}
        describedBy="asset-preset-save-desc"
      >
        <div className="flex flex-col gap-1.5">
          <DialogTitle className="text-section">
            {t("assetPresets.saveAs")}
          </DialogTitle>
          <DialogDescription
            id="asset-preset-save-desc"
            className="text-body text-fg-2"
          >
            {t("assetPresets.help")}
          </DialogDescription>
        </div>

        <label className="flex flex-col gap-1">
          <span className="text-caption text-fg-2">
            {t("assetPresets.nameLabel")}
          </span>
          <input
            className={FIELD_CLASS}
            value={draftName}
            placeholder={t("assetPresets.namePlaceholder")}
            onChange={(event) => {
              setDraftName(event.target.value);
              setError("");
            }}
            autoFocus
          />
        </label>

        <label className="flex flex-col gap-1">
          <span className="text-caption text-fg-2">
            {t("assetPresets.sourceLabel")}
          </span>
          <select
            className={FIELD_CLASS}
            value={sourceApp}
            onChange={(event) => setSourceApp(event.target.value)}
          >
            {appIds.map((app) => (
              <option key={app} value={app}>
                {appLabel(app)}
              </option>
            ))}
          </select>
        </label>

        <p className="text-caption text-fg-2">
          {snapshotIds.length === 0
            ? t("assetPresets.snapshotEmpty")
            : t("assetPresets.snapshotCount", { n: snapshotIds.length })}
        </p>

        {error && <p className="text-caption text-danger">{error}</p>}

        <div className="flex justify-end gap-2 pt-1">
          <Button
            type="button"
            variant="neutral"
            size="regular"
            disabled={pending}
            onClick={() => setSaveOpen(false)}
          >
            {t("common.cancel")}
          </Button>
          <Button
            type="button"
            variant="solid"
            size="regular"
            disabled={pending || snapshotIds.length === 0}
            onClick={() => void handleSave()}
          >
            {t("common.save")}
          </Button>
        </div>
      </V7Dialog>

      <V7Dialog
        open={applyOpen}
        onOpenChange={(next) => {
          if (!next && !pending) setApplyOpen(false);
        }}
        width={440}
        describedBy="asset-preset-apply-desc"
      >
        <div className="flex flex-col gap-1.5">
          <DialogTitle className="text-section">
            {t("assetPresets.apply")} · {selected?.name ?? ""}
          </DialogTitle>
          <DialogDescription
            id="asset-preset-apply-desc"
            className="text-body text-fg-2"
          >
            {t("assetPresets.applyHint")}
          </DialogDescription>
        </div>

        <div className="flex flex-col gap-1">
          <span className="text-caption text-fg-2">
            {t("assetPresets.targetsLabel")}
          </span>
          <div className="grid grid-cols-2 gap-1">
            {appIds.map((app) => (
              <label
                key={app}
                className="flex h-8 items-center gap-2 rounded-control px-2 text-body hover:bg-subtle"
              >
                <input
                  type="checkbox"
                  className={CHECKBOX_CLASS}
                  checked={targets.includes(app)}
                  onChange={() => toggleTarget(app)}
                />
                <span className="truncate">{appLabel(app)}</span>
              </label>
            ))}
          </div>
        </div>

        {error && <p className="text-caption text-danger">{error}</p>}

        <div className="flex justify-end gap-2 pt-1">
          <Button
            type="button"
            variant="neutral"
            size="regular"
            disabled={pending}
            onClick={() => setApplyOpen(false)}
          >
            {t("common.cancel")}
          </Button>
          <Button
            type="button"
            variant="solid"
            size="regular"
            disabled={pending}
            onClick={() => void handleApply()}
          >
            {t("assetPresets.apply")}
          </Button>
        </div>
      </V7Dialog>

      <V7ConfirmDialog
        open={deleteOpen}
        title={t("assetPresets.deleteTitle")}
        body={t("assetPresets.deleteBody", { name: selected?.name ?? "" })}
        confirmLabel={t("assetPresets.delete")}
        pending={pending}
        onConfirm={() => void handleDelete()}
        onCancel={() => setDeleteOpen(false)}
      />
    </div>
  );
}

/** 预设里的条目在这些应用上至少有一个是开的：应用对话框默认勾选它们 */
function appsOf(
  preset: AssetPreset,
  items: readonly PresetItem[],
  appIds: readonly string[],
): string[] {
  const ids = new Set(preset.itemIds);
  return appIds.filter((app) =>
    items.some((item) => ids.has(item.id) && item.enabled.includes(app)),
  );
}
