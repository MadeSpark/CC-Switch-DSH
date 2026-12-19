import { useState } from "react";
import { useTranslation } from "react-i18next";
import { FileDown, FileUp } from "lucide-react";
import { Button } from "@/components/ui/button";
import { SelectiveConfigPanel } from "@/components/settings/selective-config/SelectiveConfigPanel";
import {
  useSelectiveConfig,
  type PanelMode,
} from "@/components/settings/selective-config/useSelectiveConfig";

interface ModelPresetsTransferActionsProps {
  disabled?: boolean;
}

/**
 * 模型预设页的文件导入 / 导出入口。
 * 复用选择性配置的 JSON 格式与导入校验：这里只展示模型预设和通用参数模板，
 * 不勾选供应商、自定义应用和模型定价，因此导入预设文件不会改动其他配置。
 */
export function ModelPresetsTransferActions({
  disabled = false,
}: ModelPresetsTransferActionsProps) {
  const { t } = useTranslation();
  const [panelOpen, setPanelOpen] = useState(false);
  const [panelMode, setPanelMode] = useState<PanelMode>("export");
  const flow = useSelectiveConfig(() => setPanelOpen(false), {
    scope: "modelPresets",
  });

  const openPanel = async (kind: PanelMode) => {
    setPanelMode(kind);
    setPanelOpen(true);
    if (kind === "export") {
      await flow.openExport();
    } else {
      await flow.openImport();
    }
  };

  return (
    <>
      <Button
        type="button"
        variant="neutral"
        size="compact"
        disabled={disabled || flow.busy}
        onClick={() => void openPanel("export")}
      >
        <FileDown className="h-3.5 w-3.5" aria-hidden="true" />
        {t("modelPresets.exportFileButton", { defaultValue: "导出预设" })}
      </Button>
      <Button
        type="button"
        variant="neutral"
        size="compact"
        disabled={disabled || flow.busy}
        onClick={() => void openPanel("import")}
      >
        <FileUp className="h-3.5 w-3.5" aria-hidden="true" />
        {t("modelPresets.importFileButton", {
          defaultValue: "导入预设文件",
        })}
      </Button>
      {panelOpen && flow.catalog ? (
        <SelectiveConfigPanel
          scope="modelPresets"
          mode={panelMode === "import" ? "import" : flow.mode}
          catalog={flow.catalog}
          selection={flow.selection}
          busy={flow.busy}
          importing={flow.importing}
          importFile={flow.importFile}
          importMode={flow.importMode}
          summary={flow.summary}
          onSelectionChange={flow.setSelection}
          onImportModeChange={flow.setImportMode}
          onExport={(next) => void flow.doExport(next)}
          onImport={(next) => void flow.doImport(next)}
          onClose={flow.close}
        />
      ) : null}
    </>
  );
}
