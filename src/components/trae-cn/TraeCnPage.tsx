import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  AlertTriangle,
  CheckCircle2,
  Layers,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  Route,
  Trash2,
} from "lucide-react";
import { AppPageHeader } from "@/components/shell/AppPageHeader";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import { Button } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { ProviderIcon } from "@/components/ProviderIcon";
import { AddProviderDialog } from "@/components/providers/AddProviderDialog";
import { EditProviderDialog } from "@/components/providers/EditProviderDialog";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import type { Provider } from "@/types";
import {
  traeCnApi,
  type TraeApiFormat,
  type TraeCnMode,
  type TraeCnState,
  type TraeModelConfig,
  type TraeProvider,
} from "@/lib/api/traeCn";

function formatTime(value?: number | null): string | null {
  if (!value) return null;
  try {
    return new Date(value).toLocaleString();
  } catch {
    return null;
  }
}

/** Trae 供应商 ID 由名称生成：编辑沿用原 ID，新建按名字转 slug。 */
function slugify(value: string): string {
  return value
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

/** `EditProviderDialog` 需要通用 `Provider` 形状，这里把 Trae 的字段装进 settingsConfig。 */
function toProvider(provider: TraeProvider): Provider {
  return {
    id: provider.id,
    name: provider.name,
    notes: provider.notes || undefined,
    websiteUrl: provider.websiteUrl || undefined,
    icon: provider.icon || undefined,
    iconColor: provider.iconColor || undefined,
    settingsConfig: {
      baseUrl: provider.baseUrl,
      apiKey: provider.apiKey,
      apiFormat: provider.apiFormat ?? "openai",
      models: provider.models,
      defaultModel: provider.defaultModel,
      endpointCandidates: provider.endpointCandidates,
    },
  };
}

interface TraeConfigPayload {
  baseUrl?: string;
  apiKey?: string;
  apiFormat?: TraeApiFormat;
  models?: TraeModelConfig[];
  defaultModel?: string;
  endpointCandidates?: string[];
}

/** 表单提交回来的值 → Trae 供应商记录。 */
function fromFormValues(
  values: Omit<Provider, "id">,
  id: string,
): TraeProvider {
  const config = (values.settingsConfig ?? {}) as TraeConfigPayload;
  return {
    id,
    name: values.name.trim(),
    notes: values.notes?.trim() ?? "",
    websiteUrl: values.websiteUrl?.trim() ?? "",
    icon: values.icon?.trim() ?? "",
    iconColor: values.iconColor?.trim() ?? "",
    baseUrl: config.baseUrl?.trim() ?? "",
    apiKey: config.apiKey?.trim() ?? "",
    apiFormat: config.apiFormat ?? "openai",
    defaultModel: config.defaultModel ?? "",
    endpointCandidates: config.endpointCandidates ?? [],
    models: config.models ?? [],
  };
}

/** 自动重试上限：连续失败这么多次后停下，等用户下次改动再重新开始。 */
const RETRY_MAX = 5;

export function TraeCnPage() {
  const { t } = useTranslation();
  const [state, setState] = useState<TraeCnState | null>(null);
  const [providers, setProviders] = useState<TraeProvider[]>([]);
  const [loading, setLoading] = useState(true);
  const [syncing, setSyncing] = useState(false);
  const [pending, setPending] = useState(false);
  const [addOpen, setAddOpen] = useState(false);
  const [editing, setEditing] = useState<TraeProvider | null>(null);
  const [deleting, setDeleting] = useState<TraeProvider | null>(null);
  const [clearing, setClearing] = useState(false);
  const [lastReport, setLastReport] = useState<string | null>(null);
  /** 配置改了但还没写进 Trae：自动同步失败或正在等去抖。 */
  const [needsSync, setNeedsSync] = useState(false);
  const [syncError, setSyncError] = useState<string | null>(null);
  const [syncNonce, setSyncNonce] = useState(0);
  const syncQueue = useRef({ running: false, again: false });
  const bootSynced = useRef(false);

  const refresh = useCallback(async (quiet = false) => {
    if (!quiet) setLoading(true);
    try {
      const [nextState, nextProviders] = await Promise.all([
        traeCnApi.getState(),
        traeCnApi.listProviders(),
      ]);
      setState(nextState);
      setProviders(nextProviders);
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      toast.error(message);
    } finally {
      if (!quiet) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  /** 界面只暴露路由 / 聚合；旧配置里残留的 direct 一律按路由处理（直连已下线）。 */
  const mode: TraeCnMode = state?.mode === "aggregate" ? "aggregate" : "route";
  const activeProviderId = state?.activeProviderId ?? null;

  const activeProvider = useMemo(
    () =>
      providers.find((provider) => provider.id === activeProviderId) ?? null,
    [providers, activeProviderId],
  );

  // 去抖后的同步读的是「最新」模式 / 路由供应商 / 供应商列表，用 ref 避开闭包里的旧值。
  const modeRef = useRef(mode);
  modeRef.current = mode;
  const activeProviderIdRef = useRef(activeProviderId);
  activeProviderIdRef.current = activeProviderId;
  const providerCountRef = useRef(providers.length);
  providerCountRef.current = providers.length;

  /**
   * 把「模式 + 全部供应商」对账进 Trae。自动同步与手动重试共用这一个入口：
   * 同一时间只跑一个，跑的过程中再有改动就排队等这一次结束。
   */
  const runApplyRef = useRef<(silent: boolean) => Promise<void>>(
    async () => undefined,
  );

  /** 连续自动重试的次数；成功或用户再次变更后归零，超过上限就停下等下次变更。 */
  const retryAttempt = useRef(0);

  const runApply = useCallback(
    async (silent: boolean) => {
      if (syncQueue.current.running) {
        syncQueue.current.again = true;
        return;
      }
      syncQueue.current.running = true;
      setSyncing(true);
      setSyncError(null);
      try {
        // 供应商全删光了：把之前写进 Trae 的模型一并清掉，而不是报「没有供应商」。
        if (providerCountRef.current === 0) {
          const removed = await traeCnApi.clear();
          setLastReport(null);
          setNeedsSync(false);
          if (!silent && removed > 0) {
            toast.success(
              t("traeCn.toast.cleared", {
                defaultValue: "已从 Trae 移除 {{count}} 个模型",
                count: removed,
              }),
            );
          }
          await refresh(true);
          return;
        }
        const currentMode = modeRef.current;
        const routeId = activeProviderIdRef.current;
        const report = await traeCnApi.apply(currentMode, routeId);
        setLastReport(
          report.warnings.length > 0 ? report.warnings.join("\n") : null,
        );
        retryAttempt.current = 0;
        setNeedsSync(false);
        const changed = report.added + report.updated + report.deleted;
        if (!silent && changed > 0) {
          toast.success(
            t("traeCn.toast.synced", { defaultValue: "已同步到 Trae" }),
          );
        }
        await refresh(true);
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        retryAttempt.current += 1;
        setNeedsSync(true);
        setSyncError(message);
        setSyncNonce((value) => value + 1);
        // 只在第一次失败时弹 toast；自动重试期间只保留页面上的轻量状态文案。
        if (!silent && retryAttempt.current === 1) toast.error(message);
      } finally {
        syncQueue.current.running = false;
        setSyncing(false);
        if (syncQueue.current.again) {
          syncQueue.current.again = false;
          void runApplyRef.current(true);
        }
      }
    },
    [refresh, t],
  );
  runApplyRef.current = runApply;

  /** 记一次「需要同步」：去抖后自动跑，失败也按退避自动重试，全程无需手动点按钮。 */
  const requestSync = useCallback(() => {
    retryAttempt.current = 0;
    setNeedsSync(true);
    setSyncNonce((value) => value + 1);
  }, []);

  const signedIn = Boolean(state?.auth?.signedIn);

  useEffect(() => {
    // 未登录时只记「待同步」，登录后再补；失败按指数退避自动重试（上限 5 次）。
    if (!needsSync || !signedIn) return;
    if (retryAttempt.current >= RETRY_MAX) return;
    const delay = Math.min(700 * 2 ** retryAttempt.current, 15000);
    const timer = window.setTimeout(() => {
      void runApply(false);
    }, delay);
    return () => window.clearTimeout(timer);
  }, [needsSync, signedIn, syncNonce, runApply]);

  // 路由模式必须有一个可用的供应商（比如删掉了当前路由的那家）：没有就落到第一个。
  // 存量 direct 配置也在这里被改写成 route：直连在 Trae 侧统计不到 token 用量，已下线。
  // 同一次改写只做一次：写完后 refresh 可能先把旧状态读回来，反复 setMode 会把去抖同步一直往后推，
  // 结果一次都同步不出去。
  const autoModeTarget = useRef<string | null>(null);

  useEffect(() => {
    if (!state || (state.mode !== "route" && state.mode !== "direct")) return;
    if (providers.length === 0) return;
    const current = state.activeProviderId;
    const currentIsValid = Boolean(
      current && providers.some((provider) => provider.id === current),
    );
    if (state.mode === "route" && currentIsValid) return;
    const nextProviderId = currentIsValid ? current : providers[0].id;
    const target = `route:${nextProviderId}`;
    if (autoModeTarget.current === target) return;
    autoModeTarget.current = target;
    void (async () => {
      try {
        const updated = await traeCnApi.setMode("route", nextProviderId);
        setState(updated);
        requestSync();
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        toast.error(message);
      }
    })();
  }, [state, providers, requestSync]);

  // 打开页面时补一次：Trae 里可能少写/多写了模型，未登录就先不动。
  // 路由模式还没有落定的供应商时先等上面的校验/迁移，否则写进 Trae 的是一份没有出口的配置。
  useEffect(() => {
    if (bootSynced.current || loading || !state) return;
    if (!state.auth?.signedIn) return;
    if (providers.length > 0 && mode === "route" && !activeProviderId) return;
    const appliedCount = state.applied?.length ?? 0;
    if (providers.length === 0 && appliedCount === 0) return;
    bootSynced.current = true;
    void runApply(true);
  }, [
    loading,
    state,
    providers.length,
    mode,
    activeProviderId,
    runApply,
  ]);

  const changeMode = async (next: TraeCnMode) => {
    if (!state || next === state.mode) return;
    try {
      const updated = await traeCnApi.setMode(next, activeProviderId);
      setState(updated);
      requestSync();
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      toast.error(message);
    }
  };

  const chooseProvider = async (providerId: string) => {
    try {
      const updated = await traeCnApi.setMode(mode, providerId);
      setState(updated);
      requestSync();
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      toast.error(message);
    }
  };

  const saveProvider = async (provider: TraeProvider) => {
    setPending(true);
    try {
      await traeCnApi.saveProvider(provider);
      await refresh(true);
      toast.success(t("traeCn.toast.saved", { defaultValue: "供应商已保存" }));
      requestSync();
    } finally {
      setPending(false);
    }
  };

  /** 新增时按名称生成 ID，撞了就加序号（编辑沿用原 ID）。 */
  const uniqueProviderId = (name: string) => {
    const base = slugify(name) || `provider-${Date.now().toString(36)}`;
    if (!providers.some((provider) => provider.id === base)) return base;
    let index = 2;
    while (providers.some((provider) => provider.id === `${base}-${index}`)) {
      index += 1;
    }
    return `${base}-${index}`;
  };

  const handleAdd = async (values: Omit<Provider, "id">) => {
    await saveProvider(fromFormValues(values, uniqueProviderId(values.name)));
    setAddOpen(false);
  };

  const handleUpdate = async ({ provider }: { provider: Provider }) => {
    await saveProvider(fromFormValues(provider, provider.id));
    setEditing(null);
  };

  const handleDelete = async () => {
    if (!deleting) return;
    setPending(true);
    try {
      await traeCnApi.deleteProvider(deleting.id);
      setDeleting(null);
      await refresh(true);
      requestSync();
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      toast.error(message);
    } finally {
      setPending(false);
    }
  };

  const handleClear = async () => {
    setPending(true);
    try {
      const removed = await traeCnApi.clear();
      toast.success(
        t("traeCn.toast.cleared", {
          defaultValue: "已从 Trae 移除 {{count}} 个模型",
          count: removed,
        }),
      );
      setNeedsSync(false);
      setSyncError(null);
      await refresh();
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      toast.error(message);
    } finally {
      setPending(false);
      setClearing(false);
    }
  };

  const auth = state?.auth;
  const lastApplied = formatTime(state?.lastAppliedAt);

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <AppPageHeader
        variant="app"
        icon={<AppGlyph app="trae-cn" size={20} badgeClassName="bg-app" />}
        title={APP_DISPLAY_NAME["trae-cn"]}
        subtitle={t("traeCn.subtitle", {
          defaultValue: "自定义 API 模型：路由 / 聚合",
        })}
        actions={
          <>
            <Button
              variant="quiet"
              size="regular"
              disabled={loading}
              onClick={() => void refresh()}
            >
              <RefreshCw className={cn("h-4 w-4", loading && "animate-spin")} />
              {t("common.refresh", { defaultValue: "刷新" })}
            </Button>
            <Button
              variant="solid"
              size="regular"
              onClick={() => setAddOpen(true)}
            >
              <Plus className="h-4 w-4" />
              {t("traeCn.addProvider", { defaultValue: "新增供应商" })}
            </Button>
          </>
        }
      />

      <TraeModeTabs mode={mode} onChange={(next) => void changeMode(next)} />

      <div
        id="main-content"
        className="min-h-0 flex-1 overflow-y-auto scroll-stable"
      >
        <div className="mx-auto max-w-4xl space-y-5 px-6 pb-10 pt-4">
          {auth && !auth.signedIn && (
            <div className="rounded-lg border border-danger/40 bg-danger/5 px-4 py-3 text-sm">
              <div className="flex items-center gap-2 font-medium text-danger">
                <AlertTriangle className="h-4 w-4" />
                {t("traeCn.auth.notSignedIn", {
                  defaultValue: "读不到 Trae CN 的登录态",
                })}
              </div>
              <p className="mt-1 text-fg-2">{auth.error}</p>
              <p className="mt-1 text-caption text-fg-3">
                {t("traeCn.auth.hint", {
                  defaultValue:
                    "请先打开 Trae CN 并完成登录，CC Switch 会复用它的登录态调用官方接口。",
                })}
              </p>
            </div>
          )}

          {auth?.signedIn && (
            <div className="flex flex-wrap items-center gap-x-4 gap-y-1 rounded-lg border border-border bg-subtle px-4 py-2.5 text-caption text-fg-2">
              <span className="inline-flex items-center gap-1.5 text-fg-1">
                <CheckCircle2 className="h-3.5 w-3.5 text-success" />
                {auth.account ?? "Trae CN"}
              </span>
              {auth.expiresAt && (
                <span>
                  {t("traeCn.auth.expires", {
                    defaultValue: "登录态到期 {{time}}",
                    time: auth.expiresAt,
                  })}
                </span>
              )}
              <span>
                {t("traeCn.appliedCount", {
                  defaultValue: "已写入 {{count}} 个模型",
                  count: state?.applied.length ?? 0,
                })}
              </span>
              {lastApplied && (
                <span>
                  {t("traeCn.lastApplied", {
                    defaultValue: "上次应用 {{time}}",
                    time: lastApplied,
                  })}
                </span>
              )}
            </div>
          )}

          {needsSync && (
            <div className="rounded-lg border border-warning/40 bg-warning/5 px-4 py-2.5 text-caption text-fg-2">
              <div className="flex items-center gap-2 font-medium text-warning">
                {syncing ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <AlertTriangle className="h-3.5 w-3.5" />
                )}
                {syncing
                  ? t("traeCn.sync.syncing", {
                      defaultValue: "正在同步到 Trae…",
                    })
                  : !signedIn
                    ? t("traeCn.sync.awaitLogin", {
                        defaultValue: "配置已保存，等 Trae 登录后自动同步。",
                      })
                    : t("traeCn.sync.failed", {
                        defaultValue: "同步到 Trae 失败，将自动重试。",
                      })}
              </div>
              {!syncing && syncError && (
                <p className="mt-1 break-words text-fg-3">{syncError}</p>
              )}
            </div>
          )}

          {mode === "route" && (
            <section className="space-y-2 rounded-lg border border-border bg-surface p-4">
              <div className="text-sm font-medium text-fg-1">
                {t("traeCn.route.pickProvider", {
                  defaultValue: "当前路由到的供应商",
                })}
              </div>
              {providers.length === 0 ? (
                <p className="text-caption text-fg-3">
                  {t("traeCn.empty", {
                    defaultValue: "还没有供应商，先添加一个。",
                  })}
                </p>
              ) : (
                <div className="space-y-1.5">
                  {providers.map((provider) => (
                    <button
                      key={provider.id}
                      type="button"
                      onClick={() => void chooseProvider(provider.id)}
                      className={cn(
                        "flex w-full items-center justify-between rounded-control border px-3 py-2 text-left transition-colors",
                        provider.id === activeProviderId
                          ? "border-route-solid/60 bg-route-solid/10"
                          : "border-border hover:bg-subtle",
                      )}
                    >
                      <span className="text-sm text-fg-1">{provider.name}</span>
                      <span className="text-caption text-fg-3">
                        {provider.baseUrl}
                      </span>
                    </button>
                  ))}
                </div>
              )}
              {activeProvider && (
                <p className="text-caption text-fg-3">
                  {t("traeCn.route.activeHint", {
                    defaultValue:
                      "Trae 的请求会发到 CC Switch 本机代理，由它转发到 {{name}} 并统计用量。",
                    name: activeProvider.name,
                  })}
                </p>
              )}
            </section>
          )}

          <section className="space-y-2">
            <div className="text-sm font-medium text-fg-1">
              {t("traeCn.providers", { defaultValue: "供应商" })}
            </div>

            {loading && providers.length === 0 ? (
              <div className="flex items-center gap-2 py-6 text-sm text-fg-3">
                <Loader2 className="h-4 w-4 animate-spin" />
                {t("common.loading", { defaultValue: "加载中…" })}
              </div>
            ) : providers.length === 0 ? (
              <div className="rounded-lg border border-dashed border-border px-4 py-8 text-center text-sm text-fg-3">
                {t("traeCn.empty", {
                  defaultValue: "还没有供应商，先添加一个。",
                })}
              </div>
            ) : (
              <div className="space-y-2">
                {providers.map((provider) => (
                  <div
                    key={provider.id}
                    className="rounded-lg border border-border bg-surface p-4"
                  >
                    <div className="flex items-start justify-between gap-3">
                      <div className="min-w-0">
                        <div className="flex items-center gap-2">
                          <ProviderIcon
                            icon={provider.icon || "bytedance"}
                            name={provider.name}
                            color={provider.iconColor || undefined}
                            size={16}
                            showFallback
                          />
                          <span className="truncate text-sm font-medium text-fg-1">
                            {provider.name}
                          </span>
                        </div>
                        <div className="mt-1 truncate font-mono text-caption text-fg-3">
                          {provider.baseUrl}
                        </div>
                        {(provider.notes || provider.websiteUrl) && (
                          <div className="mt-0.5 truncate text-caption text-fg-3">
                            {provider.notes || provider.websiteUrl}
                          </div>
                        )}
                      </div>
                      <div className="flex shrink-0 items-center gap-1">
                        <Button
                          variant="quiet"
                          size="icon-compact"
                          aria-label={t("common.edit", {
                            defaultValue: "编辑",
                          })}
                          onClick={() => setEditing(provider)}
                        >
                          <Pencil className="h-4 w-4" />
                        </Button>
                        <Button
                          variant="quiet"
                          size="icon-compact"
                          aria-label={t("common.delete", {
                            defaultValue: "删除",
                          })}
                          onClick={() => setDeleting(provider)}
                        >
                          <Trash2 className="h-4 w-4" />
                        </Button>
                      </div>
                    </div>
                    <div className="mt-3 flex flex-wrap gap-1.5">
                      {provider.models.map((model) => (
                        <span
                          key={model.id}
                          className={cn(
                            "rounded-control border px-2 py-0.5 text-caption",
                            model.id === provider.defaultModel
                              ? "border-border-strong bg-subtle text-fg-1"
                              : "border-border bg-subtle text-fg-2",
                          )}
                          title={[
                            model.id,
                            model.contextWindow
                              ? `context ${model.contextWindow}`
                              : null,
                            model.reasoningEfforts.length > 0
                              ? `reasoning ${model.reasoningEfforts.join("/")}`
                              : null,
                          ]
                            .filter(Boolean)
                            .join(" · ")}
                        >
                          {model.name || model.id}
                        </span>
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </section>

          {(state?.applied.length ?? 0) > 0 && (
            <section className="space-y-2">
              <div className="flex items-center justify-between">
                <div className="text-sm font-medium text-fg-1">
                  {t("traeCn.appliedTitle", {
                    defaultValue: "CC Switch 写进 Trae 的模型",
                  })}
                </div>
                <Button
                  variant="quiet"
                  size="compact"
                  onClick={() => setClearing(true)}
                >
                  {t("traeCn.clear", { defaultValue: "全部移除" })}
                </Button>
              </div>
              <div className="divide-y divide-border overflow-hidden rounded-lg border border-border">
                {state?.applied.map((model) => (
                  <div
                    key={model.modelName}
                    className="flex items-center justify-between gap-3 bg-surface px-4 py-2"
                  >
                    <span className="truncate text-sm text-fg-1">
                      {model.displayName || model.modelName}
                    </span>
                    <span className="shrink-0 font-mono text-caption text-fg-3">
                      {model.customModelId
                        ? `#${model.customModelId}`
                        : t("traeCn.applied.pendingId", {
                            defaultValue: "待 Trae 回写 ID",
                          })}
                    </span>
                  </div>
                ))}
              </div>
              <p className="text-caption text-fg-3">
                {t("traeCn.restartHint", {
                  defaultValue:
                    "写完后请在 Trae CN 里重新打开模型选择器（必要时重启 Trae）才能看到新模型。",
                })}
              </p>
            </section>
          )}

          {lastReport && (
            <pre className="whitespace-pre-wrap rounded-lg border border-border bg-subtle px-4 py-3 text-caption text-fg-2">
              {lastReport}
            </pre>
          )}
        </div>
      </div>

      <AddProviderDialog
        open={addOpen}
        onOpenChange={setAddOpen}
        appId="trae-cn"
        onSubmit={handleAdd}
      />

      <EditProviderDialog
        open={Boolean(editing)}
        provider={editing ? toProvider(editing) : null}
        onOpenChange={(open) => {
          if (!open) setEditing(null);
        }}
        onSubmit={handleUpdate}
        appId="trae-cn"
      />

      <ConfirmDialog
        isOpen={Boolean(deleting)}
        title={t("traeCn.deleteTitle", { defaultValue: "删除供应商" })}
        message={t("traeCn.deleteMessage", {
          defaultValue:
            "删除「{{name}}」？它写进 Trae 的模型会一并清理。",
          name: deleting?.name ?? "",
        })}
        confirmText={t("common.delete", { defaultValue: "删除" })}
        onCancel={() => setDeleting(null)}
        onConfirm={() => void handleDelete()}
        pending={pending}
      />

      <ConfirmDialog
        isOpen={clearing}
        title={t("traeCn.clearTitle", {
          defaultValue: "从 Trae 移除全部模型",
        })}
        message={t("traeCn.clearMessage", {
          defaultValue:
            "会删除 CC Switch 之前写进 Trae 的所有自定义模型（不影响你自己手动加的模型）。",
        })}
        confirmText={t("traeCn.clear", { defaultValue: "全部移除" })}
        onCancel={() => setClearing(false)}
        onConfirm={() => void handleClear()}
        pending={pending}
      />
    </div>
  );
}

/** Trae 自己的两段模式切换（route / aggregate）。上游 ModeTabs 绑定 AppMode，
 *  Trae 的模式不属于 direct/route/stack 三态，所以这里用一份本地实现。 */
function TraeModeTabs({
  mode,
  onChange,
}: {
  mode: TraeCnMode;
  onChange: (mode: TraeCnMode) => void;
}) {
  const { t } = useTranslation();
  const options: { value: TraeCnMode; label: string; icon: typeof Route }[] = [
    { value: "route", label: t("traeCn.mode.route", { defaultValue: "路由" }), icon: Route },
    {
      value: "aggregate",
      label: t("traeCn.mode.aggregate", { defaultValue: "聚合" }),
      icon: Layers,
    },
  ];
  return (
    <div className="flex items-center gap-2 px-6 pt-3">
      <div className="inline-flex items-center gap-1 rounded-lg border border-border bg-subtle p-0.5">
        {options.map((option) => {
          const Icon = option.icon;
          const active = mode === option.value;
          return (
            <button
              key={option.value}
              type="button"
              onClick={() => onChange(option.value)}
              className={cn(
                "inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-sm transition-colors",
                active
                  ? "bg-bg text-fg-1 shadow-sm"
                  : "text-fg-3 hover:text-fg-1",
              )}
            >
              <Icon className="h-3.5 w-3.5" />
              {option.label}
            </button>
          );
        })}
      </div>
      <HelpTip
        title={t("traeCn.mode.label", { defaultValue: "连接模式" })}
        className="ms-1"
      >
        <span className="block">
          {t("traeCn.mode.routeHint", {
            defaultValue:
              "Trae 的请求发到 CC Switch 本机代理，由它转发到选定的供应商并统计用量。",
          })}
        </span>
        <span className="block">
          {t("traeCn.mode.aggregateHint", {
            defaultValue:
              "所有供应商的模型一次全部出现在 Trae 里，显示为「模型(供应商)」；请求经本机代理转发并统计用量。",
          })}
        </span>
      </HelpTip>
    </div>
  );
}
