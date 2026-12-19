import { useTranslation } from "react-i18next";
import { Loader2, Wrench } from "lucide-react";
import { Button } from "@/components/ui/button";
import { SettingsRow } from "@/components/settings/SettingsLayout";
import type { DshRelayIssueCode } from "@/lib/api/dsh";
import { useDshRelaySelfCheck, useRepairDshRelay } from "@/lib/query/dsh";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

interface DshRelaySelfCheckProps {
  /** 只在中转开启时诊断；关闭时显示占位提示。 */
  enabled: boolean;
}

const ISSUE_LABEL_KEYS: Record<DshRelayIssueCode, string> = {
  proxy_down: "dshRelay.selfCheck.issueProxyDown",
  ledger_missing: "dshRelay.selfCheck.issueLedgerMissing",
  port_mismatch: "dshRelay.selfCheck.issuePortMismatch",
  target_missing: "dshRelay.selfCheck.issueTargetMissing",
  orphaned_config: "dshRelay.selfCheck.issueOrphanedConfig",
};

/**
 * 「状态自检」行：进设置页自动诊断一次（窗口重新聚焦时也会重跑），
 * 发现问题就把「立即自检」换成「修复」，修复完报出修好了几项。
 */
export function DshRelaySelfCheck({ enabled }: DshRelaySelfCheckProps) {
  const { t } = useTranslation();
  const selfCheck = useDshRelaySelfCheck(enabled);
  const repair = useRepairDshRelay();
  const health = selfCheck.data;

  const issues = health?.issues ?? [];
  const hasIssues = issues.length > 0;
  const busy = selfCheck.isFetching || repair.isPending;

  let statusText: string;
  let statusClass = "text-fg-2";
  if (!enabled) {
    statusText = t("dshRelay.selfCheck.disabledHint");
    statusClass = "text-fg-3";
  } else if (selfCheck.isError) {
    statusText = t("dshRelay.selfCheck.failed", {
      detail: extractErrorMessage(selfCheck.error),
    });
    statusClass = "text-danger-text";
  } else if (repair.isSuccess && health && health.repaired.length > 0) {
    statusText = t("dshRelay.selfCheck.repaired", {
      count: health.repaired.length,
    });
    statusClass = "text-success-text";
  } else if (health?.ok) {
    statusText = t("dshRelay.selfCheck.ok");
    statusClass = "text-success-text";
  } else if (health) {
    statusText = t("dshRelay.selfCheck.issuesFound", { count: issues.length });
    statusClass = "text-warning-text";
  } else {
    statusText = t("dshRelay.selfCheck.running");
  }

  const handleRun = () => void selfCheck.refetch();

  const handleRepair = async () => {
    try {
      const result = await repair.mutateAsync();
      if (result.ok) {
        toast.success(
          t("dshRelay.selfCheck.repaired", { count: result.repaired.length }),
        );
      } else {
        toast.warning(
          t("dshRelay.selfCheck.issuesFound", { count: result.issues.length }),
        );
      }
    } catch (error) {
      console.error("[DshRelaySelfCheck] Repair failed", error);
      toast.error(
        t("dshRelay.selfCheck.failed", { detail: extractErrorMessage(error) }),
      );
    }
  };

  const control = enabled ? (
    <Button
      variant="quiet"
      size="compact"
      disabled={busy}
      onClick={hasIssues ? () => void handleRepair() : handleRun}
    >
      {busy ? (
        <Loader2 className="h-3.5 w-3.5 animate-spin" />
      ) : hasIssues ? (
        <Wrench className="h-3.5 w-3.5" />
      ) : null}
      {busy
        ? repair.isPending
          ? t("dshRelay.selfCheck.repairing")
          : t("dshRelay.selfCheck.running")
        : hasIssues
          ? t("dshRelay.selfCheck.repair")
          : t("dshRelay.selfCheck.run")}
    </Button>
  ) : null;

  const description =
    enabled && health && !busy && hasIssues ? (
      <div className="space-y-0.5">
        {issues.map((code) => {
          // 后端只发上面这几个码；认不出的码原样显示，别把未知问题藏起来。
          const key =
            ISSUE_LABEL_KEYS[code as DshRelayIssueCode] ??
            "dshRelay.selfCheck.issueUnknown";
          return (
            <div key={code} className="text-caption text-warning-text">
              · {t(key, { code })}
            </div>
          );
        })}
        {health.staleProviders.length > 0 ? (
          <div className="text-caption text-fg-3">
            {t("dshRelay.selfCheck.staleProviders", {
              names: health.staleProviders.join(", "),
            })}
          </div>
        ) : null}
      </div>
    ) : undefined;

  return (
    <SettingsRow
      label={
        busy ? (
          <span className="inline-flex items-center gap-2 text-fg-2">
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
            {repair.isPending
              ? t("dshRelay.selfCheck.repairing")
              : t("dshRelay.selfCheck.running")}
          </span>
        ) : (
          <span className={cn("text-caption font-medium", statusClass)}>
            {statusText}
          </span>
        )
      }
      description={description}
      control={control}
      className={cn(!enabled && "py-3")}
    />
  );
}
