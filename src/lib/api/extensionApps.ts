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
