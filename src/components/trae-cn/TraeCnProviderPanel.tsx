import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, Plus, Trash2 } from "lucide-react";
import { FullScreenPanel } from "@/components/common/FullScreenPanel";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { fieldClass, Input } from "@/components/ui/input";
import { ImeSafeInput } from "@/components/ui/ime-safe-input";
import { HelpTip } from "@/components/ui/help-tip";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { PresetStepContext } from "@/components/providers/forms/presetStep";
import type { PresetStepState } from "@/components/providers/forms/presetStep";
import { ProviderPresetSelector } from "@/components/providers/forms/ProviderPresetSelector";
import {
  formatReasoningLevelRangeLabel,
  ReasoningLevelsPanel,
} from "@/components/providers/forms/ReasoningLevelsPanel";
import { REQUIRED_LABEL } from "@/components/providers/forms/BasicFormFields";
import EndpointSpeedTest from "@/components/providers/forms/EndpointSpeedTest";
import {
  FetchedModelPicker,
  type FetchedModelSelection,
} from "@/components/providers/forms/FetchedModelPicker";
import {
  ApiKeySection,
  EndpointField,
  ModelDropdown,
} from "@/components/providers/forms/shared";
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

/** 一个模型的「思考等级」窗口：参数名 + 可搜索的档位多选 + 自定义档位。 */
function TraeReasoningEditor({
  efforts,
  parameter,
  onChange,
}: {
  efforts: string[];
  parameter?: string | null;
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
                placeholder="reasoning_effort"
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

export function TraeCnProviderPanel({
  isOpen,
  provider,
  pending = false,
  onClose,
  onSave,
}: TraeCnProviderPanelProps) {
  const { t } = useTranslation();
  const [step, setStep] = useState<"pick" | "form">("pick");
  const [pickerHost, setPickerHost] = useState<HTMLDivElement | null>(null);
  const selectorCount = useRef(0);
  const registerSelector = useCallback(() => {
    selectorCount.current += 1;
    return () => {
      selectorCount.current -= 1;
    };
  }, []);
  const stepState = useMemo<PresetStepState>(
    () => ({
      appId: "trae-cn",
      step,
      setStep,
      host: pickerHost,
      registerSelector,
    }),
    [step, pickerHost, registerSelector],
  );

  const [presetId, setPresetId] = useState("custom");
  const [name, setName] = useState("");
  const [notes, setNotes] = useState("");
  const [websiteUrl, setWebsiteUrl] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [defaultModel, setDefaultModel] = useState("");
  const [endpointCandidates, setEndpointCandidates] = useState<string[]>([]);
  const [rows, setRows] = useState<ModelRow[]>([emptyModel()]);
  const [error, setError] = useState<string | null>(null);
  const [fetchedModels, setFetchedModels] = useState<FetchedModel[]>([]);
  const [isFetchingModels, setIsFetchingModels] = useState(false);
  const [speedTestOpen, setSpeedTestOpen] = useState(false);

  useEffect(() => {
    if (!isOpen) return;
    setPresetId("custom");
    setName(provider?.name ?? "");
    setNotes(provider?.notes ?? "");
    setWebsiteUrl(provider?.websiteUrl ?? "");
    setBaseUrl(provider?.baseUrl ?? "");
    setApiKey(provider?.apiKey ?? "");
    setDefaultModel(provider?.defaultModel ?? "");
    setEndpointCandidates(provider?.endpointCandidates ?? []);
    setRows(toRows(provider?.models ?? []));
    setFetchedModels([]);
    setSpeedTestOpen(false);
    setError(null);
    // 新建照 Codex 那样先选预设；编辑直接进表单。
    setStep(provider ? "form" : "pick");
  }, [isOpen, provider]);

  // 表单里没有预设选择器时（理论上不会发生）直接进第 2 步，否则会停在空白页。
  useEffect(() => {
    if (isOpen && selectorCount.current === 0) {
      const timer = window.setTimeout(() => {
        if (selectorCount.current === 0) setStep("form");
      }, 0);
      return () => window.clearTimeout(timer);
    }
  }, [isOpen]);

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
    setName(draft.name);
    setWebsiteUrl(draft.websiteUrl);
    setBaseUrl(draft.baseUrl);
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
          next.push({ ...emptyModel(), id: trimmed });
        }
        return next.length > 0 ? next : [emptyModel()];
      });
    },
    [],
  );

  const handleSubmit = async () => {
    setError(null);
    const trimmedName = name.trim();
    if (!trimmedName) {
      setError(t("traeCn.form.nameRequired", { defaultValue: "请填写名称" }));
      return;
    }
    // 供应商 ID 不显示、由名称生成：编辑沿用原 ID，新建按名字转 slug，
    // 中文名转不出来时退到时间戳，避免覆盖别人的记录。
    const finalId = provider?.id ?? (slugify(trimmedName) || `provider-${Date.now().toString(36)}`);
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
        name: trimmedName,
        notes: notes.trim(),
        websiteUrl: websiteUrl.trim(),
        baseUrl: baseUrl.trim(),
        apiKey: apiKey.trim(),
        defaultModel: models.some((model) => model.id === defaultModel)
          ? defaultModel
          : "",
        endpointCandidates,
        models,
      });
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      setError(message);
      toast.error(message);
    }
  };

  const handlePanelClose = () => {
    if (step === "form" && !provider) {
      setStep("pick");
      return;
    }
    onClose();
  };

  const configuredIds = rows.map((row) => row.id.trim()).filter(Boolean);
  const defaultModelOptions: FetchedModel[] = configuredIds.map((modelId) => ({
    id: modelId,
    ownedBy: null,
  }));
  const speedTestEndpoints: EndpointCandidate[] = endpointCandidates.map(
    (url) => ({ url, isCustom: true }),
  );
  const initial = name.trim().slice(0, 1).toUpperCase();

  return (
    <FullScreenPanel
      isOpen={isOpen}
      title={
        provider
          ? t("traeCn.form.editTitle", { defaultValue: "编辑供应商" })
          : t("traeCn.form.createTitle", { defaultValue: "添加供应商" })
      }
      subtitle="Trae CN"
      onClose={handlePanelClose}
      backLabel={
        step === "form" && !provider
          ? t("providerPreset.backToPick", { defaultValue: "返回选择预设" })
          : t("provider.backToList", { defaultValue: "返回列表" })
      }
      trackUnsavedChanges={step === "form"}
      contentClassName={
        step === "pick" ? "flex h-full flex-col space-y-0 p-0" : "pt-4"
      }
      footer={
        step === "form" ? (
          <div className="flex items-center justify-end gap-2">
            <Button variant="neutral" size="regular" onClick={onClose}>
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
        ) : null
      }
    >
      <PresetStepContext.Provider value={stepState}>
        {step === "pick" && (
          <div ref={setPickerHost} className="min-h-0 flex-1" />
        )}
        <div
          className={cn(
            "space-y-5",
            step === "pick" && "hidden",
          )}
        >
          <ProviderPresetSelector
            selectedPresetId={presetId}
            presetEntries={traeCnPresetEntries}
            onPresetChange={handlePresetChange}
          />

          <div className="grid grid-cols-2 gap-4">
            <div className="space-y-2">
              <Label className={REQUIRED_LABEL} htmlFor="trae-cn-name">
                {t("provider.name", { defaultValue: "名称" })}
              </Label>
              <div className="flex items-center gap-2">
                <span
                  aria-hidden="true"
                  className="flex h-9 w-9 shrink-0 items-center justify-center rounded-[10px] border border-border bg-surface text-caption font-semibold text-fg-2"
                >
                  {initial || <Plus className="h-4 w-4" />}
                </span>
                <ImeSafeInput
                  id="trae-cn-name"
                  name="trae-cn-name"
                  value={name}
                  onValueChange={setName}
                  placeholder={t("provider.namePlaceholder", {
                    defaultValue: "例如：DeepSeek",
                  })}
                  aria-required="true"
                />
              </div>
            </div>
            <div className="space-y-2">
              <Label htmlFor="trae-cn-notes">
                {t("provider.notes", { defaultValue: "备注" })}
              </Label>
              <ImeSafeInput
                id="trae-cn-notes"
                name="trae-cn-notes"
                value={notes}
                onValueChange={setNotes}
                placeholder={t("provider.notesPlaceholder", {
                  defaultValue: "例如：公司专用账号",
                })}
              />
            </div>
          </div>

          <div className="space-y-2">
            <Label htmlFor="trae-cn-website">
              {t("provider.websiteUrl", { defaultValue: "官网链接" })}
            </Label>
            <ImeSafeInput
              id="trae-cn-website"
              name="trae-cn-website"
              value={websiteUrl}
              onValueChange={setWebsiteUrl}
              placeholder={t("providerForm.websiteUrlPlaceholder", {
                defaultValue: "https://example.com（选填）",
              })}
            />
          </div>

          <ApiKeySection
            id="trae-cn-api-key"
            label="API Key"
            value={apiKey}
            onChange={setApiKey}
            required
            shouldShowLink={Boolean(websiteUrl)}
            websiteUrl={websiteUrl}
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
                  defaultValue: "改完记得点「套用到 Trae」才会写进 Trae。",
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
                    defaultValue: "上下文窗口",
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
                    aria-label={t("traeCn.form.columnContext", {
                      defaultValue: "上下文窗口",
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

          {error && <p className="text-caption text-danger">{error}</p>}
        </div>
      </PresetStepContext.Provider>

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
    </FullScreenPanel>
  );
}
