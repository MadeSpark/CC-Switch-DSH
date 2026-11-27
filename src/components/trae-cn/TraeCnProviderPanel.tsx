import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus, Trash2 } from "lucide-react";
import { FullScreenPanel } from "@/components/common/FullScreenPanel";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { toast } from "@/lib/toast";
import type { TraeModelConfig, TraeProvider } from "@/lib/api/traeCn";

interface TraeCnProviderPanelProps {
  isOpen: boolean;
  provider: TraeProvider | null;
  pending?: boolean;
  onClose: () => void;
  onSave: (provider: TraeProvider) => Promise<void>;
}

interface ModelRow extends TraeModelConfig {
  rowKey: string;
}

let rowSeed = 0;
const nextRowKey = () => `trae-model-${++rowSeed}`;

function emptyModel(): ModelRow {
  return {
    rowKey: nextRowKey(),
    id: "",
    name: "",
    contextWindow: null,
    maxOutputTokens: null,
    reasoningParameter: "reasoning_effort",
    reasoningEfforts: [],
  };
}

function toRows(models: TraeModelConfig[]): ModelRow[] {
  if (models.length === 0) return [emptyModel()];
  return models.map((model) => ({
    rowKey: nextRowKey(),
    id: model.id,
    name: model.name ?? "",
    contextWindow: model.contextWindow ?? null,
    maxOutputTokens: model.maxOutputTokens ?? null,
    reasoningParameter: model.reasoningParameter ?? "reasoning_effort",
    reasoningEfforts: Array.isArray(model.reasoningEfforts)
      ? model.reasoningEfforts
      : [],
  }));
}

function slugify(value: string): string {
  return value
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

function parseOptionalNumber(value: string): number | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed) || parsed <= 0) return null;
  return Math.floor(parsed);
}

export function TraeCnProviderPanel({
  isOpen,
  provider,
  pending = false,
  onClose,
  onSave,
}: TraeCnProviderPanelProps) {
  const { t } = useTranslation();
  const [id, setId] = useState("");
  const [idTouched, setIdTouched] = useState(false);
  const [name, setName] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [rows, setRows] = useState<ModelRow[]>([emptyModel()]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!isOpen) return;
    setId(provider?.id ?? "");
    setIdTouched(Boolean(provider));
    setName(provider?.name ?? "");
    setBaseUrl(provider?.baseUrl ?? "");
    setApiKey(provider?.apiKey ?? "");
    setRows(toRows(provider?.models ?? []));
    setError(null);
  }, [isOpen, provider]);

  const updateRow = (rowKey: string, patch: Partial<ModelRow>) => {
    setRows((list) =>
      list.map((row) => (row.rowKey === rowKey ? { ...row, ...patch } : row)),
    );
  };

  const handleNameChange = (value: string) => {
    setName(value);
    if (!idTouched) {
      setId(slugify(value));
    }
  };

  const handleSubmit = async () => {
    setError(null);
    const fallbackId = `provider-${Date.now().toString(36)}`;
    const finalId = (idTouched ? id : slugify(name) || fallbackId).trim();
    if (!finalId) {
      setError(
        t("traeCn.form.idRequired", { defaultValue: "请填写供应商 ID" }),
      );
      return;
    }
    const models: TraeModelConfig[] = rows
      .map((row) => ({
        id: row.id.trim(),
        name: row.name.trim(),
        contextWindow: row.contextWindow ?? null,
        maxOutputTokens: row.maxOutputTokens ?? null,
        reasoningParameter:
          row.reasoningEfforts.length > 0
            ? (row.reasoningParameter ?? "reasoning_effort")
            : null,
        reasoningEfforts: row.reasoningEfforts,
      }))
      .filter((model) => model.id.length > 0);
    if (models.length === 0) {
      setError(
        t("traeCn.form.modelsRequired", { defaultValue: "至少填一个模型 ID" }),
      );
      return;
    }
    try {
      await onSave({
        id: finalId,
        name: name.trim() || finalId,
        baseUrl: baseUrl.trim(),
        apiKey: apiKey.trim(),
        models,
      });
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      setError(message);
      toast.error(message);
    }
  };

  return (
    <FullScreenPanel
      isOpen={isOpen}
      title={
        provider
          ? t("traeCn.form.editTitle", { defaultValue: "编辑供应商" })
          : t("traeCn.form.createTitle", { defaultValue: "添加供应商" })
      }
      subtitle="Trae CN"
      onClose={onClose}
      trackUnsavedChanges
      contentClassName="px-6 py-5 space-y-5"
      footer={
        <div className="flex items-center justify-end gap-2">
          <Button variant="quiet" size="regular" onClick={onClose}>
            {t("common.cancel", { defaultValue: "取消" })}
          </Button>
          <Button
            variant="solid"
            size="regular"
            disabled={pending}
            onClick={() => void handleSubmit()}
          >
            {t("common.save", { defaultValue: "保存" })}
          </Button>
        </div>
      }
    >
      <div className="grid gap-4 sm:grid-cols-2">
        <div className="space-y-1.5">
          <Label htmlFor="trae-cn-name">
            {t("traeCn.form.name", { defaultValue: "供应商名称" })}
          </Label>
          <Input
            id="trae-cn-name"
            value={name}
            placeholder="DeepSeek"
            onChange={(event) => handleNameChange(event.target.value)}
          />
        </div>
        <div className="space-y-1.5">
          <Label htmlFor="trae-cn-id">
            {t("traeCn.form.id", { defaultValue: "供应商 ID" })}
          </Label>
          <Input
            id="trae-cn-id"
            value={id}
            placeholder="deepseek"
            onChange={(event) => {
              setIdTouched(true);
              setId(event.target.value);
            }}
          />
        </div>
        <div className="space-y-1.5 sm:col-span-2">
          <Label htmlFor="trae-cn-base-url">
            {t("traeCn.form.baseUrl", { defaultValue: "Base URL" })}
          </Label>
          <Input
            id="trae-cn-base-url"
            value={baseUrl}
            placeholder="https://api.deepseek.com"
            onChange={(event) => setBaseUrl(event.target.value)}
          />
          <p className="text-caption text-fg-3">
            {t("traeCn.form.baseUrlHint", {
              defaultValue:
                "填到 /v1 即可；已带 /chat/completions 也可以。路由与聚合模式由 CC Switch 接上，直连模式用这个地址。",
            })}
          </p>
        </div>
        <div className="space-y-1.5 sm:col-span-2">
          <Label htmlFor="trae-cn-api-key">
            {t("traeCn.form.apiKey", { defaultValue: "API Key" })}
          </Label>
          <Input
            id="trae-cn-api-key"
            value={apiKey}
            type="password"
            placeholder="sk-..."
            onChange={(event) => setApiKey(event.target.value)}
          />
        </div>
      </div>

      <div className="space-y-2">
        <div className="flex items-center justify-between">
          <Label>{t("traeCn.form.models", { defaultValue: "模型" })}</Label>
          <Button
            variant="neutral"
            size="compact"
            onClick={() => setRows((list) => [...list, emptyModel()])}
          >
            <Plus className="h-3.5 w-3.5" />
            {t("traeCn.form.addModel", { defaultValue: "添加模型" })}
          </Button>
        </div>
        <div className="space-y-2">
          {rows.map((row) => (
            <div
              key={row.rowKey}
              className="space-y-2 rounded-lg border border-border bg-surface p-3"
            >
              <div className="grid gap-2 sm:grid-cols-[1fr_1fr_auto]">
                <Input
                  value={row.id}
                  placeholder={t("traeCn.form.modelId", {
                    defaultValue: "模型 ID（发送给上游的名字）",
                  })}
                  onChange={(event) =>
                    updateRow(row.rowKey, { id: event.target.value })
                  }
                />
                <Input
                  value={row.name}
                  placeholder={t("traeCn.form.modelName", {
                    defaultValue: "在 Trae 里显示的名字（可留空）",
                  })}
                  onChange={(event) =>
                    updateRow(row.rowKey, { name: event.target.value })
                  }
                />
                <Button
                  variant="quiet"
                  size="icon-compact"
                  aria-label={t("common.delete", { defaultValue: "删除" })}
                  disabled={rows.length === 1}
                  onClick={() =>
                    setRows((list) =>
                      list.filter((item) => item.rowKey !== row.rowKey),
                    )
                  }
                >
                  <Trash2 className="h-4 w-4" />
                </Button>
              </div>
              <div className="grid gap-2 sm:grid-cols-2">
                <div className="space-y-1">
                  <Label className="text-caption text-fg-3">
                    {t("traeCn.form.contextWindow", {
                      defaultValue: "最大上下文（留空＝Trae 默认）",
                    })}
                  </Label>
                  <Input
                    value={row.contextWindow ?? ""}
                    inputMode="numeric"
                    placeholder="131072"
                    onChange={(event) =>
                      updateRow(row.rowKey, {
                        contextWindow: parseOptionalNumber(event.target.value),
                      })
                    }
                  />
                </div>
                <div className="space-y-1">
                  <Label className="text-caption text-fg-3">
                    {t("traeCn.form.maxOutput", {
                      defaultValue: "最大输出（留空＝Trae 默认）",
                    })}
                  </Label>
                  <Input
                    value={row.maxOutputTokens ?? ""}
                    inputMode="numeric"
                    placeholder="8192"
                    onChange={(event) =>
                      updateRow(row.rowKey, {
                        maxOutputTokens: parseOptionalNumber(
                          event.target.value,
                        ),
                      })
                    }
                  />
                </div>
              </div>
              <div className="grid gap-2 sm:grid-cols-2">
                <div className="space-y-1">
                  <Label className="text-caption text-fg-3">
                    {t("traeCn.form.reasoningParam", {
                      defaultValue: "思考等级参数名",
                    })}
                  </Label>
                  <Input
                    value={row.reasoningParameter ?? ""}
                    placeholder="reasoning_effort"
                    onChange={(event) =>
                      updateRow(row.rowKey, {
                        reasoningParameter: event.target.value,
                      })
                    }
                  />
                </div>
                <div className="space-y-1">
                  <Label className="text-caption text-fg-3">
                    {t("traeCn.form.reasoningEfforts", {
                      defaultValue: "思考等级（逗号分隔，留空＝不声明）",
                    })}
                  </Label>
                  <Input
                    value={row.reasoningEfforts.join(", ")}
                    placeholder="low, medium, high"
                    onChange={(event) =>
                      updateRow(row.rowKey, {
                        reasoningEfforts: event.target.value
                          .split(",")
                          .map((value) => value.trim())
                          .filter(Boolean),
                      })
                    }
                  />
                </div>
              </div>
            </div>
          ))}
        </div>
      </div>

      {error && <p className="text-caption text-danger">{error}</p>}
    </FullScreenPanel>
  );
}
