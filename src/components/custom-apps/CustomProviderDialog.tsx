import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2, Plus, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { FullScreenPanel } from "@/components/common/FullScreenPanel";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { toast } from "@/lib/toast";
import type { Provider } from "@/types";

interface CustomProviderDialogProps {
  isOpen: boolean;
  appName: string;
  provider?: Provider | null;
  pending?: boolean;
  onCancel: () => void;
  onConfirm: (provider: Provider) => void;
}

/** 自定义应用里的一个模型条目：只是一条 id/名称，外加可选的窗口大小。 */
interface DshModel {
  rowKey: string;
  id: string;
  name?: string;
  contextWindow?: number;
  reasoningEfforts?: unknown;
}

/** 表单行键：只在渲染时用来稳定 React 的 key，保存前会被剥掉。 */
function withRowKeys(models: Omit<DshModel, "rowKey">[]): DshModel[] {
  return models.map((model, index) => ({ ...model, rowKey: `model-${index}` }));
}

function readModels(provider?: Provider | null): DshModel[] {
  const raw = provider?.settingsConfig?.models;
  if (!Array.isArray(raw)) return [];
  return withRowKeys(
    raw
      .map((item) => {
        if (typeof item === "string") return { id: item, name: "" };
        const record = item as Record<string, unknown>;
        return {
          id: typeof record.id === "string" ? record.id : "",
          name: typeof record.name === "string" ? record.name : "",
          contextWindow:
            typeof record.contextWindow === "number"
              ? record.contextWindow
              : undefined,
          // 非法档位表也必须带回表单，否则打开编辑再保存会把脏值静默洗掉。
          reasoningEfforts: record.reasoningEfforts,
        };
      })
      .filter((item) => item.id.trim().length > 0),
  );
}

function readString(settings: unknown, key: string): string {
  if (!settings || typeof settings !== "object") return "";
  const value = (settings as Record<string, unknown>)[key];
  return typeof value === "string" ? value : "";
}

/** DSH 原生支持的思考等级，由弱到强；模型级 reasoningEfforts 只认这七档。 */
const REASONING_LEVELS = [
  "off",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
] as const;

type ReasoningIssue =
  | { kind: "valueRequired"; level: string }
  | { kind: "needsLevel" }
  | { kind: "unknownLevel"; level: string };

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/**
 * 校验模型声明的推理等级表。缺省（继承模型目录）与 `false`（声明非推理模型）
 * 都合法；其余必须是「档位 → API 参数值」的对象：每个档位都有非空参数值
 * （只有 off 允许 null）、至少声明一个非 off 档位、档位名属于原生七档。
 *
 * 非法档位表要显式拦下而不是静默洗掉 —— 否则「打开编辑再保存」会悄悄改写
 * 用户落盘的配置。
 */
function reasoningIssue(value: unknown): ReasoningIssue | undefined {
  if (value === undefined || value === false) return undefined;
  if (!isPlainObject(value)) return { kind: "needsLevel" };
  const entries = Object.entries(value);
  if (entries.length === 0) return { kind: "needsLevel" };

  for (const [level, wire] of entries) {
    const valid =
      (typeof wire === "string" && wire.trim().length > 0) ||
      (wire === null && level === "off");
    if (!valid) return { kind: "valueRequired", level };
  }

  for (const [level] of entries) {
    if (!(REASONING_LEVELS as readonly string[]).includes(level)) {
      return { kind: "unknownLevel", level };
    }
  }

  if (!entries.some(([level]) => level !== "off")) {
    return { kind: "needsLevel" };
  }
  return undefined;
}

/** 模型行编辑器：每行一个模型 ID，可增删。 */
function ModelRowsEditor({
  models,
  onChange,
}: {
  models: DshModel[];
  onChange: (models: DshModel[]) => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="space-y-2">
      {models.map((model, index) => (
        <div key={model.rowKey} className="flex items-center gap-2">
          <Input
            value={model.id}
            placeholder={t("customApps.dialog.modelIdPlaceholder", {
              defaultValue: "模型 ID",
            })}
            onChange={(event) => {
              const next = [...models];
              next[index] = { ...model, id: event.target.value };
              onChange(next);
            }}
          />
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={t("common.delete")}
            onClick={() => onChange(models.filter((_, i) => i !== index))}
          >
            <Trash2 className="h-4 w-4" />
          </Button>
        </div>
      ))}
      <Button
        type="button"
        variant="neutral"
        size="compact"
        onClick={() =>
          onChange([
            ...models,
            { rowKey: `model-new-${models.length}`, id: "", name: "" },
          ])
        }
      >
        <Plus className="h-3.5 w-3.5" />
        {t("customApps.dialog.addModel", { defaultValue: "添加模型" })}
      </Button>
    </div>
  );
}

export function CustomProviderDialog({
  isOpen,
  appName,
  provider,
  pending = false,
  onCancel,
  onConfirm,
}: CustomProviderDialogProps) {
  const { t } = useTranslation();
  const [id, setId] = useState("");
  const [idManuallyEdited, setIdManuallyEdited] = useState(false);
  const [displayName, setDisplayName] = useState("");
  const [baseURL, setBaseURL] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [apiKeyEnv, setApiKeyEnv] = useState("");
  const [api, setApi] = useState("openai-completions");
  const [maxTokens, setMaxTokens] = useState("");
  const [models, setModels] = useState<DshModel[]>([]);
  const [defaultModel, setDefaultModel] = useState("");

  useEffect(() => {
    if (!isOpen) return;
    const settings = provider?.settingsConfig;
    setId(provider?.id ?? "");
    setIdManuallyEdited(false);
    setDisplayName(provider?.name ?? "");
    setBaseURL(readString(settings, "baseURL"));
    setApiKey(readString(settings, "apiKey"));
    setApiKeyEnv(readString(settings, "apiKeyEnv"));
    setApi(
      readString(settings, "api") === "openai-completions"
        ? "openai-completions"
        : "openai-completions",
    );
    setMaxTokens(readString(settings, "maxTokens"));
    const parsedModels = readModels(provider);
    setModels(parsedModels);
    setDefaultModel(
      typeof settings?.defaultModel === "string"
        ? settings.defaultModel
        : (parsedModels[0]?.id ?? ""),
    );
  }, [isOpen, provider]);

  // 新供应商的 ID 跟随名称；用户手动改过 ID 后不再覆盖。
  useEffect(() => {
    if (idManuallyEdited || provider) return;
    const slug = displayName
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "");
    setId(slug);
  }, [displayName, idManuallyEdited, provider]);

  const validModels = models.filter((model) => model.id.trim().length > 0);
  const normalizedId = id.trim().toLowerCase();
  const canSubmit =
    !pending &&
    /^[a-z0-9][a-z0-9-]*$/.test(normalizedId) &&
    displayName.trim().length > 0 &&
    /^https?:\/\//i.test(baseURL.trim()) &&
    apiKey.trim().length > 0 &&
    validModels.length > 0;

  const submit = () => {
    if (!canSubmit) return;
    for (const model of validModels) {
      const issue = reasoningIssue(model.reasoningEfforts);
      if (!issue) continue;
      const reason =
        issue.kind === "needsLevel"
          ? t("dshReasoning.needsLevel")
          : issue.kind === "valueRequired"
            ? t("dshReasoning.valueRequired", { level: issue.level })
            : t("dshReasoning.unknownLevel", { level: issue.level });
      toast.error(
        t("customApps.dialog.reasoningInvalid", {
          model: model.id.trim(),
          reason,
        }),
      );
      return;
    }
    onConfirm({
      id: normalizedId,
      name: displayName.trim(),
      settingsConfig: {
        baseURL: baseURL.trim(),
        apiKey: apiKey.trim(),
        api,
        apiKeyEnv: apiKeyEnv.trim() || undefined,
        maxTokens: maxTokens.trim() || undefined,
        defaultModel: defaultModel.trim() || undefined,
        models: validModels.map((model) => {
          const {
            rowKey: _rowKey,
            id: modelId,
            name: modelName,
            ...extra
          } = model;
          return {
            ...extra,
            id: modelId.trim(),
            name: (modelName ?? "").trim() || modelId.trim(),
          };
        }),
      },
      category: "custom",
    });
  };

  return (
    <FullScreenPanel
      isOpen={isOpen}
      trackUnsavedChanges
      title={
        provider
          ? t("provider.editProviderNamed", { name: provider.name })
          : t("provider.addNewProvider")
      }
      subtitle={appName}
      backLabel={t("provider.backToList")}
      onClose={onCancel}
      contentClassName="pt-4"
      footer={
        <>
          <Button
            type="button"
            variant="neutral"
            size="regular"
            onClick={onCancel}
            disabled={pending}
          >
            {t("common.cancel")}
          </Button>
          <Button
            type="submit"
            form="custom-provider-form"
            variant="solid"
            size="regular"
            disabled={!canSubmit}
          >
            {pending ? <Loader2 className="h-4 w-4 animate-spin" /> : null}
            {t("common.save")}
          </Button>
        </>
      }
    >
      <form
        id="custom-provider-form"
        className="space-y-6"
        onSubmit={(event) => {
          event.preventDefault();
          submit();
        }}
      >
        <div className="space-y-2">
          <Label htmlFor="custom-provider-id">
            {t("opencode.providerKey")}
          </Label>
          <Input
            id="custom-provider-id"
            value={id}
            placeholder={t("opencode.providerKeyPlaceholder")}
            onChange={(event) => {
              setIdManuallyEdited(true);
              setId(event.target.value);
            }}
            onBlur={(event) =>
              setId(event.currentTarget.value.trim().toLowerCase())
            }
            disabled={Boolean(provider)}
          />
        </div>
        <div className="space-y-2">
          <Label htmlFor="custom-provider-name">{t("provider.name")}</Label>
          <Input
            id="custom-provider-name"
            value={displayName}
            placeholder={t("provider.namePlaceholder")}
            onChange={(event) => setDisplayName(event.target.value)}
          />
        </div>

        <div className="space-y-2">
          <Label htmlFor="custom-provider-base-url">
            {t("provider.baseUrl")}
          </Label>
          <Input
            id="custom-provider-base-url"
            value={baseURL}
            placeholder="https://api.example.com/v1"
            onChange={(event) => setBaseURL(event.target.value)}
          />
        </div>

        <div className="space-y-2">
          <Label htmlFor="custom-provider-api-key">
            {t("provider.apiKey")}
          </Label>
          <Input
            id="custom-provider-api-key"
            value={apiKey}
            type="password"
            autoComplete="off"
            onChange={(event) => setApiKey(event.target.value)}
          />
        </div>

        <div className="space-y-2">
          <Label htmlFor="custom-provider-models">
            {t("customApps.dialog.modelsLabel", {
              defaultValue: "模型 ID（每行一个，第一个为默认）",
            })}
          </Label>
          <ModelRowsEditor models={models} onChange={setModels} />
        </div>

        <p className="text-xs text-fg-3">
          {t("customApps.dialog.routingNote")}
        </p>
      </form>
    </FullScreenPanel>
  );
}
