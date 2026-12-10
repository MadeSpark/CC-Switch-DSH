import {
  useMutation,
  useQuery,
  useQueryClient,
  type QueryClient,
} from "@tanstack/react-query";
import { dshApi, dshRelaySelfCheck, type DshRelayStatus } from "@/lib/api/dsh";
import { proxyKeys } from "./proxy";

export const dshKeys = {
  all: ["dsh"] as const,
  currentState: ["dsh", "currentState"] as const,
  relayStatus: ["dsh", "relayStatus"] as const,
  relaySelfCheck: ["dsh", "relaySelfCheck"] as const,
};

export const invalidateDshProviderCaches = async (queryClient: QueryClient) => {
  await Promise.all([
    queryClient.invalidateQueries({ queryKey: dshKeys.currentState }),
    queryClient.invalidateQueries({
      queryKey: ["providers", "deepseek-harness"],
    }),
  ]);
};

export function useDshCurrentState(enabled = true) {
  return useQuery({
    queryKey: dshKeys.currentState,
    queryFn: () => dshApi.getCurrentState(),
    enabled,
  });
}

/**
 * DSH 中转状态。命令未就绪（后端还没实现）或读取失败时保持静默：
 * 不重试、不弹错，由设置页降级成「状态不可用」。
 * 5s 内不重复读：设置页来回切换分区时不必每次都问后端。
 */
export function useDshRelayStatus(enabled = true) {
  return useQuery({
    queryKey: dshKeys.relayStatus,
    queryFn: () => dshApi.getRelayStatus(),
    enabled,
    retry: false,
    refetchOnWindowFocus: false,
    staleTime: 5_000,
  });
}

/**
 * DSH 中转自检（repair=false 只诊断不修改）。中转开关开着才跑：
 * 组件挂载时和窗口重新聚焦时各诊断一次（沿用全局 refetchOnWindowFocus 默认值），
 * 命令未就绪或失败时保持静默，由界面显示「自检失败」。
 */
export function useDshRelaySelfCheck(enabled = true) {
  return useQuery({
    queryKey: dshKeys.relaySelfCheck,
    queryFn: () => dshRelaySelfCheck(false),
    enabled,
    retry: false,
    refetchOnWindowFocus: true,
  });
}

/** 自检发现问题后的「修复」：repair=true，结果写回自检缓存并刷新中转状态列表。 */
export function useRepairDshRelay() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => dshRelaySelfCheck(true),
    onSuccess: (health) => {
      queryClient.setQueryData(dshKeys.relaySelfCheck, health);
      // 修复会重写 provider 地址，状态页签里的列表要跟着刷新
      void queryClient.invalidateQueries({ queryKey: dshKeys.relayStatus });
    },
  });
}

function applyRelayStatus(
  queryClient: QueryClient,
  status: DshRelayStatus,
): void {
  queryClient.setQueryData(dshKeys.relayStatus, status);
  // 开中转时后端会顺手把本地路由服务拉起来（attach → ensure_running），关掉也不会停它：
  // 侧栏的「需要处理」红点只看 proxyStatus，不在这里刷新的话一次 running:false 会一直挂着，
  // 明明在路由模式，左栏却只剩一个红点。
  void queryClient.invalidateQueries({ queryKey: proxyKeys.status });
  // 两个开关同时写进 settings.json，让设置查询过期以免别处读到旧值
  void queryClient.invalidateQueries({ queryKey: ["settings"] });
  // 开/关中转会改写各 provider 的 baseURL，列表里的地址必须跟着刷新
  void invalidateDshProviderCaches(queryClient);
}

/**
 * 切换后仍有多少 provider 指着中转地址。
 *
 * 后端可能只换回了一部分（文件被 Harness 占着等），这时不能对外说「已还原为直连」，
 * 界面要照实显示还在走中转，并提示下次重试。
 */
export const relayedCount = (status: DshRelayStatus): number =>
  status.providers.filter((provider) => provider.relayed).length;

/** 开/关「使用 CC Switch 中转 DSH 请求」。 */
export function useSetDshRelay() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (enabled: boolean) => dshApi.setRelay(enabled),
    onSuccess: (status) => applyRelayStatus(queryClient, status),
  });
}

/** 开/关「退出 CC Switch 时自动还原直连地址」。 */
export function useSetDshRestoreOnExit() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (enabled: boolean) => dshApi.setRestoreOnExit(enabled),
    onSuccess: (status) => applyRelayStatus(queryClient, status),
  });
}
