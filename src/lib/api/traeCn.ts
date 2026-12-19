import { invoke } from "@tauri-apps/api/core";

/** Trae 里一个自定义模型的可配置项。 */
export interface TraeModelConfig {
  id: string;
  name: string;
  /** 最大上下文（prompt_max_tokens）；留空交给 Trae 默认值。 */
  contextWindow?: number | null;
  /** 最大输出 token；留空交给 Trae 默认值。 */
  maxOutputTokens?: number | null;
  /** 思考等级参数名，默认 reasoning_effort。 */
  reasoningParameter?: string | null;
  /** 思考等级可选值；空数组表示不声明思考等级。 */
  reasoningEfforts: string[];
}

export type TraeApiFormat = "openai" | "responses" | "anthropic";

export interface TraeProvider {
  id: string;
  name: string;
  /** 供应商官网，列表卡片与 API Key 说明用。 */
  websiteUrl?: string;
  /** 备注。 */
  notes?: string;
  /** 图标名称（如 "openai"）。 */
  icon?: string;
  /** 图标颜色（Hex）。 */
  iconColor?: string;
  baseUrl: string;
  apiKey: string;
  /** API 格式：OpenAI Chat Completions / OpenAI Responses / Anthropic Messages。 */
  apiFormat?: TraeApiFormat;
  /** 默认模型：写入 Trae 时排在最前。 */
  defaultModel?: string;
  /** 测速面板里手工加过的请求地址。 */
  endpointCandidates?: string[];
  models: TraeModelConfig[];
}

export interface TraeAppliedModel {
  modelName: string;
  displayName: string;
  baseUrl: string;
  customModelId?: number | null;
  providerId?: string | null;
  signature: string;
}

export interface TraeAuthSummary {
  signedIn: boolean;
  account?: string | null;
  userId?: string | null;
  expiresAt?: string | null;
  error?: string | null;
}

/** Trae 页面只支持「路由 / 聚合」：直连会把明文 API Key 写进 Trae 云端且无法统计用量，已移除。 */
export type TraeCnMode = "route" | "aggregate";

/** 后端可能残留旧配置 direct；读取时按路由迁移处理。 */
export type TraeCnStoredMode = TraeCnMode | "direct";

export interface TraeCnState {
  mode: TraeCnStoredMode;
  activeProviderId?: string | null;
  applied: TraeAppliedModel[];
  lastAppliedAt?: number | null;
  auth: TraeAuthSummary;
}

export interface TraeApplyReport {
  mode: TraeCnMode;
  added: number;
  updated: number;
  deleted: number;
  unchanged: number;
  applied: TraeAppliedModel[];
  warnings: string[];
}

export const traeCnApi = {
  async getState(): Promise<TraeCnState> {
    return await invoke("trae_cn_state");
  },

  async listProviders(): Promise<TraeProvider[]> {
    return await invoke("trae_cn_list_providers");
  },

  async saveProvider(provider: TraeProvider): Promise<TraeProvider> {
    return await invoke("trae_cn_save_provider", { provider });
  },

  async deleteProvider(id: string): Promise<boolean> {
    return await invoke("trae_cn_delete_provider", { id });
  },

  async setMode(
    mode: TraeCnMode,
    activeProviderId?: string | null,
  ): Promise<TraeCnState> {
    return await invoke("trae_cn_set_mode", {
      mode,
      activeProviderId: activeProviderId ?? null,
    });
  },

  async apply(
    mode: TraeCnMode,
    activeProviderId?: string | null,
  ): Promise<TraeApplyReport> {
    return await invoke("trae_cn_apply", {
      mode,
      activeProviderId: activeProviderId ?? null,
    });
  },

  async clear(): Promise<number> {
    return await invoke("trae_cn_clear");
  },

  async probeAuth(): Promise<TraeAuthSummary> {
    return await invoke("trae_cn_probe_auth");
  },
};
