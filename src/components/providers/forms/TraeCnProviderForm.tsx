import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useForm } from "react-hook-form";
import { ChevronDown, Plus, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Form } from "@/components/ui/form";
import { Label } from "@/components/ui/label";
import { fieldClass, Input } from "@/components/ui/input";
import { HelpTip } from "@/components/ui/help-tip";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import type { ProviderFormData } from "@/lib/schemas/provider";
import { BasicFormFields } from "./BasicFormFields";
import { ProviderPresetSelector } from "./ProviderPresetSelector";
import {
  formatReasoningLevelRangeLabel,
  ReasoningLevelsPanel,
} from "./ReasoningLevelsPanel";
import EndpointSpeedTest from "./EndpointSpeedTest";
import {
  FetchedModelPicker,
  type FetchedModelSelection,
} from "./FetchedModelPicker";
import { ApiKeySection, EndpointField, ModelDropdown } from "./shared";
import {
  fetchModelsForConfig,
  showFetchModelsError,
  type FetchedModel,
} from "@/lib/api/model-fetch";
import {
  findTraeCnPreset,
  traeCnPresetDraft,
  traeCnPresetEntries,
} from "@/config/traeCnProviderPresets";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import type { EndpointCandidate } from "@/types";
import type { TraeApiFormat, TraeModelConfig } from "@/lib/api/traeCn";
import { applyPresetToTraeModel } from "@/lib/traeModelPresets";
import { ModelPresetMatchDialog } from "@/components/model-presets/ModelPresetMatchDialog";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import type { ProviderFormProps } from "./ProviderForm";

interface TraeConfig {
  baseUrl?: string;
  apiKey?: string;
  apiFormat?: TraeApiFormat;
  models?: TraeModelConfig[];
  defaultModel?: string;
  endpointCandidates?: string[];
}

interface ModelRow extends TraeModelConfig {
  rowKey: string;
}

/** Trae 自定义模型常见的 reasoning 参数值；也允许自己填。 */
const TRAE_REASONING_LEVELS = [
  "none",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
  "default",
] as const;

/** Trae 官方「API 格式」下拉的三种协议，顺序和官方 UI 一致。 */
const TRAE_API_FORMATS: readonly TraeApiFormat[] = [
  "openai",
  "responses",
  "anthropic",
];

/** 没填思考参数名时，各协议在 Trae 里的默认值。 */
function defaultReasoningParameter(apiFormat: TraeApiFormat): string {
  if (apiFormat === "anthropic") return "output_config.effort";
  if (apiFormat === "responses") return "reasoning.effort";
  return "reasoning_effort";
}

/**
 * 模型行栅格：照 Codex 模型目录的排法（一行一列，md+ 才分栏），Trae 多一列
 * 「最大输出」——它的 config_detail 里 max_tokens 和 prompt_max_tokens 是分开的。
 */
const MODEL_GRID =
  "md:grid-cols-[minmax(0,1.1fr)_minmax(0,1fr)_110px_110px_minmax(0,1fr)_36px]";

let rowSeed = 0;
const nextRowKey = () => `trae-model-${++rowSeed}`;

function emptyModel(): ModelRow {
  return {
    rowKey: nextRowKey(),
    id: "",
    name: "",
    contextWindow: null,
    maxOutputTokens: null,
    reasoningParameter: "",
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
    reasoningParameter: model.reasoningParameter ?? "",
    reasoningEfforts: Array.isArray(model.reasoningEfforts)
      ? model.reasoningEfforts
      : [],
  }));
}

function parseOptionalNumber(value: string): number | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed) || parsed <= 0) return null;
  return Math.floor(parsed);
}

function readConfig(value: unknown): TraeConfig {
  if (!value || typeof value !== "object" || Array.isArray(value)) return {};
  return value as TraeConfig;
}

/** 一个模型的「思考等级」窗口：参数名 + 可搜索的档位多选 + 自定义档位。 */
function TraeReasoningEditor({
  efforts,
  parameter,
  parameterPlaceholder = "reasoning_effort",
  onChange,
}: {
  efforts: string[];
  parameter?: string | null;
  parameterPlaceholder?: string;
  onChange: (patch: {
    reasoningEfforts?: string[];
    reasoningParameter?: string;
  }) => void;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);

  const canonical = TRAE_REASONING_LEVELS as readonly string[];
  const levels = [
    ...canonical,
    ...efforts.filter((level) => !canonical.includes(level)),
  ];
  const label =
    efforts.length > 0
      ? formatReasoningLevelRangeLabel(efforts, canonical)
      : t("traeCn.form.reasoningNotSet", { defaultValue: "未设置" });

  const toggle = (level: string) => {
    const picked = efforts.includes(level)
      ? efforts.filter((item) => item !== level)
      : [...efforts, level];
    const ordered = [
      ...canonical.filter((item) => picked.includes(item)),
      ...picked.filter((item) => !canonical.includes(item)),
    ];
    onChange({ reasoningEfforts: ordered });
  };

  return (
    <Popover modal={false} open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          role="combobox"
          aria-expanded={open}
          aria-label={t("traeCn.form.columnReasoning", {
            defaultValue: "思考等级",
          })}
          className={cn(
            fieldClass,
            "flex h-9 items-center justify-between gap-1 whitespace-nowrap text-start data-[state=open]:border-ring data-[state=open]:ring-[3px] data-[state=open]:ring-ring/20",
          )}
        >
          <span className={cn("truncate", efforts.length === 0 && "text-fg-3")}>
            {label}
          </span>
          <ChevronDown className="h-4 w-4 shrink-0 opacity-50" />
        </button>
      </PopoverTrigger>
      <PopoverContent
        side="bottom"
        align="start"
        sideOffset={6}
        avoidCollisions
        collisionPadding={8}
        className="z-[1000] flex max-h-[var(--radix-popover-content-available-height)] w-[var(--radix-popover-trigger-width)] min-w-[20rem] flex-col border-border p-0"
      >
        <ReasoningLevelsPanel
          levels={levels}
          selected={efforts}
          onToggle={toggle}
          searchPlaceholder={t("codexConfig.reasoningLevelsSearch", {
            defaultValue: "Search reasoning levels...",
          })}
          emptyLabel={t("codexConfig.reasoningLevelsEmpty", {
            defaultValue: "No levels",
          })}
          allowCustom
          customPlaceholder={t("traeCn.form.reasoningAddPlaceholder", {
            defaultValue: "自定义档位，如 default",
          })}
          addLabel={t("traeCn.form.reasoningAdd", { defaultValue: "添加" })}
          onAddLevel={(level) => {
            if (efforts.includes(level)) return;
            onChange({ reasoningEfforts: [...efforts, level] });
          }}
          footer={
            <div className="space-y-1">
              <span className="text-xs text-fg-2">
                {t("traeCn.form.reasoningParam", {
                  defaultValue: "思考等级参数名",
                })}
              </span>
              <Input
                value={parameter ?? ""}
                placeholder={parameterPlaceholder}
                onChange={(event) =>
                  onChange({ reasoningParameter: event.target.value })
                }
                className="h-8"
              />
            </div>
          }
        />
      </PopoverContent>
    </Popover>
  );
}

/**
 * Trae CN 的供应商表单：走和 DSH 完全一样的添加 / 编辑代码路径
 * （`AddProviderDialog` / `EditProviderDialog` → `ProviderForm`），
 * 这里只提供 Trae 自己的字段。
 *
 * 表单值里的 `settingsConfig` 和 `services::trae_cn` 存进 `providers.settings_config`
 * 的 JSON 是同一份形状：baseUrl / apiKey / models / defaultModel / endpointCandidates。
 */
export function TraeCnProviderForm({
  initialData,
  onSubmit,
  onCancel,
  submitLabel,
  showButtons = true,
  onSubmittingChange,
  onSubmitReadyChange,
}: ProviderFormProps) {
  const { t } = useTranslation();
  const isEdit = Boolean(initialData);
  const initial = useMemo(
    () => readConfig(initialData?.settingsConfig),
    [initialData?.settingsConfig],
  );

  const [presetId, setPresetId] = useState("custom");
  const [baseUrl, setBaseUrl] = useState(initial.baseUrl ?? "");
  const [apiKey, setApiKey] = useState(initial.apiKey ?? "");
  const [apiFormat, setApiFormat] = useState<TraeApiFormat>(
    initial.apiFormat ?? "openai",
  );
  const [defaultModel, setDefaultModel] = useState(initial.defaultModel ?? "");
  const [endpointCandidates, setEndpointCandidates] = useState<string[]>(
    initial.endpointCandidates ?? [],
  );
  const [rows, setRows] = useState<ModelRow[]>(() =>
    toRows(initial.models ?? []),
  );
  const [error, setError] = useState<string | null>(null);
  const [fetchedModels, setFetchedModels] = useState<FetchedModel[]>([]);
  const [isFetchingModels, setIsFetchingModels] = useState(false);
  const [speedTestOpen, setSpeedTestOpen] = useState(false);
  const [presetMatchOpen, setPresetMatchOpen] = useState(false);
  const [busy, setBusy] = useState(false);

  const form = useForm<ProviderFormData>({
    defaultValues: {
      name: initialData?.name ?? "",
      notes: initialData?.notes ?? "",
      websiteUrl: initialData?.websiteUrl ?? "",
      icon: initialData?.icon ?? "",
      iconColor: initialData?.iconColor ?? "",
      settingsConfig: JSON.stringify(initial),
    },
  });
  const name = form.watch("name");

  const configuredIds = rows.map((row) => row.id.trim()).filter(Boolean);
  const ready = Boolean(
    name.trim() &&
      baseUrl.trim() &&
      apiKey.trim() &&
      configuredIds.length > 0,
  );
  useEffect(() => {
    onSubmitReadyChange?.(ready);
  }, [ready, onSubmitReadyChange]);

  const updateRow = (rowKey: string, patch: Partial<ModelRow>) => {
    setRows((list) =>
      list.map((row) => (row.rowKey === rowKey ? { ...row, ...patch } : row)),
    );
  };

  const addRow = (modelId = "") => {
    const trimmed = modelId.trim();
    setRows((list) => {
      if (trimmed && list.some((row) => row.id.trim() === trimmed)) return list;
      const row = emptyModel();
      return [...list, trimmed ? { ...row, id: trimmed } : row];
    });
  };

  /** 选了一个预设：名称、官网、请求地址、模型清单一次填好。 */
  const handlePresetChange = (nextPresetId: string) => {
    setPresetId(nextPresetId);
    if (nextPresetId === "custom") return;
    const preset = findTraeCnPreset(nextPresetId);
    if (!preset) return;
    const draft = traeCnPresetDraft(preset);
    form.reset({
      ...form.getValues(),
      name: draft.name,
      websiteUrl: draft.websiteUrl,
    });
    setBaseUrl(draft.baseUrl);
    setApiFormat("openai");
    setDefaultModel(draft.defaultModel);
    setRows(toRows(draft.models));
    setError(null);
  };

  const handleFetchModels = useCallback(() => {
    if (!baseUrl || !apiKey) {
      showFetchModelsError(null, t, {
        hasApiKey: Boolean(apiKey),
        hasBaseUrl: Boolean(baseUrl),
      });
      return;
    }
    setIsFetchingModels(true);
    fetchModelsForConfig(baseUrl, apiKey)
      .then((models) => {
        setFetchedModels(models);
        if (models.length === 0) {
          toast.info(t("providerForm.fetchModelsEmpty"));
        }
      })
      .catch((cause) => {
        console.warn("[TraeCn] Fetch models failed:", cause);
        showFetchModelsError(cause, t);
      })
      .finally(() => setIsFetchingModels(false));
  }, [baseUrl, apiKey, t]);

  const handleApplyFetchedModels = useCallback(
    ({ add, remove }: FetchedModelSelection) => {
      const removeSet = new Set(remove.map((value) => value.trim()));
      setRows((list) => {
        const next = list.filter((row) => !removeSet.has(row.id.trim()));
        const seen = new Set(next.map((row) => row.id.trim()));
        for (const value of add) {
          const trimmed = value.trim();
          if (!trimmed || seen.has(trimmed)) continue;
          seen.add(trimmed);
          // 拉回来的模型没有显示名，默认就用模型 ID 顶上，别给用户留一片空白。
          next.push({ ...emptyModel(), id: trimmed, name: trimmed });
        }
        return next.length > 0 ? next : [emptyModel()];
      });
    },
    [],
  );

  const defaultModelOptions: FetchedModel[] = configuredIds.map((modelId) => ({
    id: modelId,
    ownedBy: null,
  }));
  const speedTestEndpoints: EndpointCandidate[] = endpointCandidates.map(
    (url) => ({ url, isCustom: true }),
  );

  return (
    <Form {...form}>
      <form
        id="provider-form"
        className="space-y-6"
        onSubmit={form.handleSubmit(async (identity) => {
          if (busy) return;
          setError(null);
          const trimmedName = identity.name.trim();
          if (!trimmedName) {
            setError(
              t("traeCn.form.nameRequired", { defaultValue: "请填写名称" }),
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
                  ? row.reasoningParameter?.trim() || null
                  : null,
              reasoningEfforts: row.reasoningEfforts,
            }))
            .filter((model) => model.id.length > 0);
          if (models.length === 0) {
            setError(
              t("traeCn.form.modelsRequired", {
                defaultValue: "至少填一个模型 ID",
              }),
            );
            return;
          }
          setBusy(true);
          onSubmittingChange?.(true);
          const config: TraeConfig = {
            baseUrl: baseUrl.trim(),
            apiKey: apiKey.trim(),
            apiFormat,
            models,
            defaultModel: models.some((model) => model.id === defaultModel)
              ? defaultModel
              : "",
            endpointCandidates,
          };
          try {
            await onSubmit({
              ...identity,
              name: trimmedName,
              notes: identity.notes?.trim() ?? "",
              websiteUrl: identity.websiteUrl?.trim() ?? "",
              presetCategory: undefined,
              settingsConfig: JSON.stringify(config),
            });
          } catch (cause) {
            const message =
              cause instanceof Error ? cause.message : String(cause);
            setError(message);
            toast.error(message);
          } finally {
            setBusy(false);
            onSubmittingChange?.(false);
          }
        })}
      >
        {!isEdit && (
          <ProviderPresetSelector
            selectedPresetId={presetId}
            presetEntries={traeCnPresetEntries}
            onPresetChange={handlePresetChange}
          />
        )}

        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}

        <fieldset
          disabled={busy}
          className="min-w-0 space-y-6 border-0 p-0 disabled:opacity-50"
        >
          <BasicFormFields form={form} />

          <ApiKeySection
            id="trae-cn-api-key"
            label="API Key"
            value={apiKey}
            onChange={setApiKey}
            required
            shouldShowLink={Boolean(form.watch("websiteUrl"))}
            websiteUrl={form.watch("websiteUrl") ?? ""}
          />

          <EndpointField
            id="trae-cn-base-url"
            label={t("traeCn.form.baseUrl", { defaultValue: "API 请求地址" })}
            value={baseUrl}
            onChange={setBaseUrl}
            placeholder="https://api.deepseek.com/v1"
            help={t("traeCn.form.baseUrlHint", {
              defaultValue:
                "填到 /v1 即可；已带 /chat/completions 也可以。路由与聚合模式由 CC Switch 接上，直连模式用这个地址。",
            })}
            onManageClick={() => setSpeedTestOpen(true)}
          />

          <div className="space-y-2">
            <div className="flex items-center gap-0.5">
              <Label htmlFor="trae-cn-api-format">
                {t("traeCn.form.apiFormat", { defaultValue: "API 格式" })}
              </Label>
              <HelpTip
                title={t("traeCn.form.apiFormat", { defaultValue: "API 格式" })}
              >
                {t("traeCn.form.apiFormatHint", {
                  defaultValue:
                    "决定 Trae 用哪种协议请求这家：OpenAI Chat Completions 会补 /chat/completions，Responses 补 /responses，Anthropic 补 /v1/messages。路由 / 聚合模式只支持 OpenAI Chat Completions。",
                })}
              </HelpTip>
            </div>
            <Select
              value={apiFormat}
              onValueChange={(value) => setApiFormat(value as TraeApiFormat)}
            >
              <SelectTrigger id="trae-cn-api-format" className="w-full">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {TRAE_API_FORMATS.map((format) => (
                  <SelectItem key={format} value={format}>
                    {t(`traeCn.form.apiFormat_${format}`, {
                      defaultValue:
                        format === "openai"
                          ? "OpenAI Chat Completions"
                          : format === "responses"
                            ? "OpenAI Responses API"
                            : "Anthropic Messages",
                    })}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>

          <div className="space-y-3">
            <div className="space-y-1">
              <div className="flex items-center justify-between gap-3">
                <div className="flex items-center gap-0.5">
                  <Label>
                    {t("traeCn.form.models", { defaultValue: "模型列表" })}
                  </Label>
                  <HelpTip
                    title={t("traeCn.form.models", {
                      defaultValue: "模型列表",
                    })}
                  >
                    {t("traeCn.form.modelsHelp", {
                      defaultValue:
                        "这些模型会写进 Trae 的自定义模型列表，选中后请求直达这家。默认模型排在最前。",
                    })}
                  </HelpTip>
                </div>
                <div className="flex flex-wrap justify-end gap-1">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    className="h-7"
                    disabled={configuredIds.length === 0}
                    onClick={() => setPresetMatchOpen(true)}
                  >
                    {t("modelPresets.match.open", {
                      defaultValue: "一键匹配预设",
                    })}
                  </Button>
                  <FetchedModelPicker
                    models={fetchedModels}
                    configuredModelIds={configuredIds}
                    onApply={handleApplyFetchedModels}
                    onFetch={handleFetchModels}
                    isFetching={isFetchingModels}
                    metadataSource={{ baseUrl }}
                  />
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => addRow()}
                    className="h-7 gap-1"
                  >
                    <Plus className="h-3.5 w-3.5" />
                    {t("traeCn.form.addModel", { defaultValue: "手动新增" })}
                  </Button>
                </div>
              </div>
              <p className="text-xs leading-relaxed text-fg-2">
                {t("traeCn.form.modelListHint", {
                  defaultValue: "保存后会自动同步到 Trae，失败时会自动重试。",
                })}
              </p>
            </div>

            <div className="space-y-2">
              <div
                className={cn(
                  "hidden gap-2 px-1 text-xs font-medium text-fg-2 md:grid",
                  MODEL_GRID,
                )}
              >
                <span>
                  {t("traeCn.form.columnDisplay", { defaultValue: "显示名" })}
                </span>
                <span>
                  {t("traeCn.form.columnModel", {
                    defaultValue: "实际请求模型",
                  })}
                </span>
                <span>
                  {t("traeCn.form.columnContext", {
                    defaultValue: "最大上下文",
                  })}
                </span>
                <span>
                  {t("traeCn.form.columnOutput", { defaultValue: "最大输出" })}
                </span>
                <span>
                  {t("traeCn.form.columnReasoning", {
                    defaultValue: "思考等级",
                  })}
                </span>
                <span />
              </div>

              {rows.map((row) => (
                <div
                  key={row.rowKey}
                  className={cn("grid grid-cols-1 gap-2", MODEL_GRID)}
                >
                  <Input
                    value={row.name}
                    placeholder={t("traeCn.form.modelName", {
                      defaultValue: "在 Trae 里显示的名字（可留空）",
                    })}
                    aria-label={t("traeCn.form.columnDisplay", {
                      defaultValue: "显示名",
                    })}
                    onChange={(event) =>
                      updateRow(row.rowKey, { name: event.target.value })
                    }
                  />
                  <div className="flex gap-1">
                    <Input
                      value={row.id}
                      placeholder={t("traeCn.form.modelId", {
                        defaultValue: "模型 ID（发送给上游的名字）",
                      })}
                      aria-label={t("traeCn.form.columnModel", {
                        defaultValue: "实际请求模型",
                      })}
                      className="flex-1"
                      onChange={(event) =>
                        updateRow(row.rowKey, { id: event.target.value })
                      }
                    />
                    {fetchedModels.length > 0 && (
                      <ModelDropdown
                        models={fetchedModels}
                        onSelect={(modelId) =>
                          updateRow(row.rowKey, {
                            id: modelId,
                            name: row.name || modelId,
                          })
                        }
                      />
                    )}
                  </div>
                  <Input
                    type="number"
                    min={1}
                    inputMode="numeric"
                    value={row.contextWindow ?? ""}
                    placeholder="131072"
                    title={t("traeCn.form.contextWindow", {
                      defaultValue: "最大上下文（留空＝Trae 默认）",
                    })}
                    aria-label={t("traeCn.form.columnContext", {
                      defaultValue: "最大上下文（留空＝Trae 默认）",
                    })}
                    onChange={(event) =>
                      updateRow(row.rowKey, {
                        contextWindow: parseOptionalNumber(event.target.value),
                      })
                    }
                  />
                  <Input
                    type="number"
                    min={1}
                    inputMode="numeric"
                    value={row.maxOutputTokens ?? ""}
                    placeholder="8192"
                    aria-label={t("traeCn.form.columnOutput", {
                      defaultValue: "最大输出",
                    })}
                    onChange={(event) =>
                      updateRow(row.rowKey, {
                        maxOutputTokens: parseOptionalNumber(
                          event.target.value,
                        ),
                      })
                    }
                  />
                  <TraeReasoningEditor
                    efforts={row.reasoningEfforts}
                    parameter={row.reasoningParameter}
                    parameterPlaceholder={defaultReasoningParameter(apiFormat)}
                    onChange={(patch) => updateRow(row.rowKey, patch)}
                  />
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label={t("common.delete", { defaultValue: "删除" })}
                    disabled={rows.length === 1}
                    onClick={() =>
                      setRows((list) =>
                        list.filter((item) => item.rowKey !== row.rowKey),
                      )
                    }
                    className="h-9 w-9 justify-self-end text-fg-2 hover:text-destructive"
                  >
                    <Trash2 className="h-4 w-4" />
                  </Button>
                </div>
              ))}
            </div>
          </div>

          {presetMatchOpen && (
            <ModelPresetMatchDialog
              models={rows}
              applyPreset={(row, params) => ({
                ...applyPresetToTraeModel(row, params),
                rowKey: row.rowKey,
              })}
              onApply={setRows}
              onClose={() => setPresetMatchOpen(false)}
            />
          )}

          <div className="space-y-2">
            <div className="flex items-center gap-0.5">
              <Label htmlFor="trae-cn-default-model">
                {t("traeCn.form.defaultModel", { defaultValue: "默认模型" })}
              </Label>
              <HelpTip
                title={t("traeCn.form.defaultModel", {
                  defaultValue: "默认模型",
                })}
              >
                {t("traeCn.form.defaultModelHint", {
                  defaultValue:
                    "写入 Trae 时排在最前，Trae 的模型选择器里第一个就是它。留空则按上面的顺序。",
                })}
              </HelpTip>
            </div>
            <div className="flex gap-1">
              <Input
                id="trae-cn-default-model"
                value={defaultModel}
                onChange={(event) => setDefaultModel(event.target.value)}
                placeholder={t("traeCn.form.defaultModelPlaceholder", {
                  defaultValue: "例如: deepseek-v4.1-flash",
                })}
                className="flex-1"
              />
              {defaultModelOptions.length > 0 && (
                <ModelDropdown
                  models={defaultModelOptions}
                  onSelect={setDefaultModel}
                />
              )}
            </div>
          </div>
        </fieldset>

        {showButtons && (
          <div className="flex justify-end gap-2">
            <Button
              type="button"
              variant="neutral"
              onClick={onCancel}
              disabled={busy}
            >
              {t("common.cancel", { defaultValue: "取消" })}
            </Button>
            <Button
              type="submit"
              variant="solid"
              disabled={busy || !ready}
            >
              {submitLabel}
            </Button>
          </div>
        )}
      </form>

      {speedTestOpen && (
        <EndpointSpeedTest
          appId="trae-cn"
          value={baseUrl}
          onChange={setBaseUrl}
          initialEndpoints={speedTestEndpoints}
          visible={speedTestOpen}
          onClose={() => setSpeedTestOpen(false)}
          autoSelect={false}
          onAutoSelectChange={() => undefined}
          onCustomEndpointsChange={(urls) => setEndpointCandidates(urls)}
        />
      )}
    </Form>
  );
}
