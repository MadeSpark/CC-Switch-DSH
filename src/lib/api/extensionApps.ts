import { invoke } from "@tauri-apps/api/core";

/** 第三方安装器维护的应用的探测结果（只读）。 */
export interface DesktopAppStatus {
  installed: boolean;
  version: string | null;
  location: string | null;
}

export const extensionAppsApi = {
  /** Trae CN 只做安装探测：CC Switch 不代装也不代升级。 */
  async getTraeCnStatus(): Promise<DesktopAppStatus> {
    return await invoke("get_trae_cn_desktop_status");
  },
};

/** DSH Desktop 安装状态（官方 feed 探测结果）。 */
export interface DshDesktopStatus {
  installed: boolean;
  version: string | null;
  installPath: string | null;
  channel: string;
  feedVersion: string | null;
  updateAvailable: boolean;
  supported: boolean;
  latestError: string | null;
}

export type DshChannel = "stable" | "nightly";

/** DSH Desktop 桌面端安装 / 更新（只走 download.deepseek.com 官方渠道）。 */
export const dshDesktopApi = {
  async status(): Promise<DshDesktopStatus> {
    return await invoke("get_dsh_desktop_status");
  },

  async install(channel?: DshChannel): Promise<DshDesktopStatus> {
    return await invoke("install_dsh_desktop", { channel: channel ?? null });
  },

  async uninstall(): Promise<void> {
    return await invoke("uninstall_dsh_desktop");
  },
};
