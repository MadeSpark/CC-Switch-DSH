import { useCallback } from "react";
import { useTranslation } from "react-i18next";
import { useProviderStats } from "@/lib/query/usage";
import { TablePagination, useClientPagination } from "./TablePagination";
import { cn } from "@/lib/utils";
import { fmtInt, getLocaleFromLanguage, getResolvedLang } from "./format";
import {
  getUsageTableColumnWidths,
  usageTable,
  useElementWidth,
  type UsageTableColumnSizing,
} from "./usageTable";
import { getUsageProviderLabel, usageProviderTitle } from "./providerLabel";
import {
  CacheHitRateCell,
  CacheHitRateHeader,
  PerformanceCells,
  PerformanceHeaders,
  SortableHeader,
} from "./statsColumns";
import { useStatsSort } from "./statsSort";
import type { ProviderStats, UsageRangeSelection } from "@/types/usage";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import { useTokenFormat } from "@/hooks/useTokenFormat";

interface ProviderStatsTableProps {
  range: UsageRangeSelection;
  appType?: string;
  providerName?: string;
  model?: string;
  refreshIntervalMs: number;
}

const COLUMN_SIZING: readonly UsageTableColumnSizing[] = [
  { base: 92, grow: 1 },
  { base: 64 },
  { base: 76 },
  { base: 82 },
  { base: 72 },
  { base: 76 },
  { base: 86 },
  { base: 68 },
];

export function ProviderStatsTable({
  range,
  appType,
  providerName,
  model,
  refreshIntervalMs,
}: ProviderStatsTableProps) {
  const { t, i18n } = useTranslation();
  const { money, moneyTitle } = useMoneyFormat();
  const { tokens } = useTokenFormat();
  const locale = getLocaleFromLanguage(getResolvedLang(i18n));
  const [scrollerRef, scrollerWidth] = useElementWidth<HTMLDivElement>();
  const columnWidths = getUsageTableColumnWidths(COLUMN_SIZING, scrollerWidth);
  const tableMinWidth = columnWidths.reduce((sum, width) => sum + width, 0);
  const { data: stats, isLoading } = useProviderStats(
    range,
    { appType, providerName, model },
    {
      refetchInterval: refreshIntervalMs > 0 ? refreshIntervalMs : false,
    },
  );

  // 画板：默认按请求数排序（后端按成本排）；点表头换列、再点反过来。名称按界面上显示的标签排
  const getName = useCallback(
    (stat: ProviderStats) => getUsageProviderLabel(stat.providerName, t).label,
    [t],
  );
  const { sort, rows, onSort } = useStatsSort(stats, getName);
  const pagination = useClientPagination(
    rows,
    JSON.stringify([range, appType, providerName, model, sort]),
  );

  if (isLoading) {
    return <div className={usageTable.skeleton} />;
  }

  return (
    <div className="flex flex-col">
      <div ref={scrollerRef} className={usageTable.scroller}>
        {/* 和请求日志同一套列组与取宽：数值列保持基准，名称按面板宽度伸缩 */}
        <table
          className={cn(usageTable.table, "w-full table-fixed")}
          style={{ minWidth: tableMinWidth }}
          aria-label={t("usage.providerStats")}
        >
          <colgroup>
            {columnWidths.map((width, index) => (
              <col key={index} style={{ width }} />
            ))}
          </colgroup>
          <thead>
            <tr className={usageTable.headRow}>
              <SortableHeader sortKey="name" sort={sort} onSort={onSort}>
                {t("usage.provider")}
              </SortableHeader>
              <SortableHeader sortKey="requests" sort={sort} onSort={onSort}>
                {t("usage.requests")}
              </SortableHeader>
              <SortableHeader
                sortKey="cost"
                sort={sort}
                onSort={onSort}
                className={usageTable.groupGap}
              >
                {t("usage.cost")}
              </SortableHeader>
              <SortableHeader
                sortKey="tokens"
                sort={sort}
                onSort={onSort}
                className={usageTable.groupGap}
              >
                {t("usage.tokens")}
              </SortableHeader>
              <CacheHitRateHeader sort={sort} onSort={onSort} />
              <PerformanceHeaders sort={sort} onSort={onSort} />
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 ? (
              <tr>
                <td colSpan={8} className={usageTable.empty}>
                  {t("usage.noData")}
                </td>
              </tr>
            ) : (
              pagination.pageRows.map((stat) => {
                const provider = getUsageProviderLabel(stat.providerName, t);
                return (
                  <tr
                    key={JSON.stringify([stat.appType, stat.providerId])}
                    className={usageTable.row}
                  >
                    <td
                      className={cn(
                        usageTable.td,
                        usageTable.denseCell,
                        "overflow-hidden",
                      )}
                    >
                      <span
                        className="block truncate"
                        title={usageProviderTitle(provider)}
                      >
                        {provider.label}
                      </span>
                    </td>
                    <td className={cn(usageTable.td, usageTable.denseCell)}>
                      {fmtInt(stat.requestCount, locale)}
                    </td>
                    <td
                      className={cn(
                        usageTable.td,
                        usageTable.denseCell,
                        usageTable.denseGroupGap,
                        "font-medium",
                      )}
                      title={moneyTitle(stat.totalCost, 6)}
                    >
                      {money(stat.totalCost, 2)}
                    </td>
                    <td
                      className={cn(
                        usageTable.td,
                        usageTable.denseCell,
                        usageTable.denseGroupGap,
                      )}
                      title={fmtInt(stat.totalTokens, locale)}
                    >
                      {tokens(stat.totalTokens, locale)}
                    </td>
                    <CacheHitRateCell stat={stat} locale={locale} />
                    <PerformanceCells stat={stat} />
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>
      <TablePagination
        page={pagination.page}
        totalPages={pagination.totalPages}
        total={pagination.total}
        onPageChange={pagination.setPage}
      />
    </div>
  );
}
