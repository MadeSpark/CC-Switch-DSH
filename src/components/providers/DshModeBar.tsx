import { useState } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import type { Provider } from "@/types";
import { useProvidersQuery } from "@/lib/query";
import { useDshRelayStatus } from "@/lib/query/dsh";
import { cn } from "@/lib/utils";
import { MODE_TONE, ModeTabs } from "./mode/ModeTabs";
import { DshRelayNotice } from "./DshRelayNotice";
import { DshRelaySheet } from "./DshRelaySheet";

type DshView = "providers" | "dshRelay";

interface DshModeBarProps {
  providers?: Provider[];
  view: DshView;
  onViewChange: (view: DshView) => void;
}

/**
 * 直连时 DSH 用哪个模型。后端不再回报运行期的当前模型（`get_dsh_current_state` 已删），
 * 只能从这张卡自己的配置里取：显式写的 model / defaultModel，否则第一个发布的模型。
 */
function providerModel(provider: Provider | undefined): string {
  if (!provider) return "";
  const config: Record<string, unknown> = provider.settingsConfig ?? {};
  for (const key of ["model", "defaultModel"]) {
    const value = config[key];
    if (typeof value === "string" && value.trim()) return value.trim();
  }
  const models = config.models;
  if (!models || typeof models !== "object") return "";
  const [first] = Object.keys(models);
  return first ?? "";
}

/**
 * DSH 的连接模式行：两段 tab 只负责查看，生效的那段带模式色圆点。
 * 说明行跟着「正在看的那一段」走——只有看的和生效的一致时才说目标是谁，
 * 免得「看着直连、其实在走中转」。说明通过 portal 挂进模式行右侧的空位，
 * 和 Claude Code 的模式行同一个位置。
 */
export function DshModeBar({
  providers = [],
  view,
  onViewChange,
}: DshModeBarProps) {
  const { t } = useTranslation();
  const { data: relay } = useDshRelayStatus();
  // DSH 的当前供应商存在库里；settings.json 没有 currentProviderDsh 字段。
  const { data: dshState } = useProvidersQuery("dsh");
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [statusSlot, setStatusSlot] = useState<HTMLDivElement | null>(null);
  const modeView = view === "dshRelay" ? "route" : "direct";
  const active = relay?.attached ? "route" : "direct";

  const relayedProviders = (relay?.providers ?? []).filter(
    (provider) => provider.relayed,
  );
  const routeTarget =
    relayedProviders.length === 1
      ? relayedProviders[0].name || relayedProviders[0].providerId
      : t("dshRelay.modeStatus.routeValue", { count: relayedProviders.length });

  const currentProviderId = dshState?.currentProviderId ?? "";
  const currentProvider =
    (currentProviderId
      ? dshState?.providers?.[currentProviderId]
      : undefined) ??
    providers.find((provider) => provider.id === currentProviderId);
  const currentName = currentProvider?.name || currentProviderId;
  const currentModel = providerModel(currentProvider);
  const directTarget = currentName
    ? currentModel
      ? `${currentName} · ${currentModel}`
      : currentName
    : "";

  const status =
    modeView !== active
      ? null
      : active === "route"
        ? { lead: t("mode.status.routeLead"), value: `→ ${routeTarget}` }
        : { lead: t("mode.status.directLead"), value: directTarget };

  return (
    <div data-scope="dsh-mode" className="shrink-0 space-y-3">
      <ModeTabs
        modes={["direct", "route"]}
        active={active}
        view={modeView}
        onView={(mode) =>
          onViewChange(mode === "route" ? "dshRelay" : "providers")
        }
        onOpenRouteSettings={
          modeView === "route" && active === "route"
            ? () => setSettingsOpen(true)
            : undefined
        }
        searchSlotRef={setStatusSlot}
        helpTitle={t("dshRelay.help.title")}
        helpContent={
          <>
            <span className="block">{t("dshRelay.help.direct")}</span>
            <span className="block">{t("dshRelay.help.route")}</span>
          </>
        }
      />
      {statusSlot && status
        ? createPortal(
            <span
              title={`${status.lead} ${status.value}`}
              className="inline-flex min-w-0 max-w-full items-center gap-1.5 rounded-full border border-border bg-surface px-2.5 py-1 text-body"
            >
              <span
                aria-hidden="true"
                className={cn(
                  "h-1.5 w-1.5 shrink-0 rounded-full",
                  MODE_TONE[active].dot,
                )}
              />
              <span className="shrink-0 text-fg-2">{status.lead}</span>
              {status.value ? (
                <>
                  <span aria-hidden="true" className="text-fg-3">
                    ·
                  </span>
                  <span className="min-w-0 truncate font-medium text-fg-1">
                    {status.value}
                  </span>
                </>
              ) : null}
            </span>,
            statusSlot,
          )
        : null}
      <DshRelayNotice view={modeView} className="mx-6" />
      <DshRelaySheet open={settingsOpen} onOpenChange={setSettingsOpen} />
    </div>
  );
}
