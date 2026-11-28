import { ModelPresetMatchDialog } from "@/components/model-presets/ModelPresetMatchDialog";
import { applyPresetToDshModel } from "@/lib/dshModelPresets";
import type { DshModel } from "@/components/providers/forms/helpers/deepseekHarnessFormUtils";

interface DshModelPresetMatchDialogProps {
  models: DshModel[];
  onApply: (models: DshModel[]) => void;
  onClose: () => void;
}

/** DSH 专用的预设匹配弹窗：套用逻辑和通用弹窗分开，DSH 行为保持不变。 */
export function DshModelPresetMatchDialog({
  models,
  onApply,
  onClose,
}: DshModelPresetMatchDialogProps) {
  return (
    <ModelPresetMatchDialog
      models={models}
      applyPreset={applyPresetToDshModel}
      onApply={onApply}
      onClose={onClose}
    />
  );
}
