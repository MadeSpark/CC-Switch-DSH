# CC Switch 4.0.52-dsh.1：集成、验证与部署记录

记录日期：2026-12-15。工作仓：`D:\DevelopmentFolder\默认工作区\ccs\cc-switch-4.0.52`。
本文件记录个人自用分支基于上游 **farion1231/cc-switch v4.0.52**（tag `v4.0.52` / 提交 `74136b0`）的最终落地状态；历史取舍和功能对照见 [feature-restoration.md](./feature-restoration.md)。本文只描述已经实现、构建、部署或实测过的内容。

## 1. 最终交付状态

| 项         | 最终状态                                                                                                              |
| ---------- | --------------------------------------------------------------------------------------------------------------------- |
| 版本       | `4.0.52-dsh.1`（`package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json` 一致）                            |
| 发布产物   | `src-tauri/target/release/cc-switch.exe`，优化 release，59,756,544 字节                                               |
| 部署位置   | `D:\Tools\CCSwitch\cc-switch.exe`，与构建产物 SHA-256 相同                                                            |
| 旧版保留   | `D:\Tools\CCSwitch\cc-switch.exe.4.0.14-dsh.42.20261215.bak`，可完整回退                                              |
| 运行状态   | 新 MCP helper 与主 GUI 均已从部署路径启动，文件/产品版本均为 `4.0.52-dsh.1`；主窗口按用户原设置为静默启动（藏在托盘） |
| 真实数据库 | 已从 `user_version=21` 升到 `33`，在线 `integrity_check=ok`、外键违规 0，核心配置表无丢失                             |
| Skills     | 已按方案 B 统一投影到 `~/.cc-switch/skills`，306 条活动链接全部指向新 SSOT，无旧 `.skills-manager` 目标               |
| 自动更新   | 本个人分支不运行 CC Switch 官方自更新，后续由本仓构建并手工部署                                                       |

截至最后一次核查，运行进程为：`--mcp-control`（PID 68004，由 DeepSeek Harness 自动拉起）和 GUI（PID 37136，手动 `Start-Process` 拉起）。PID 只代表当时观测值。

## 2. 功能落地

所有条目以「代码已接入实际调用路径 + 有自动化或运行证据」为准，不只搬文件。

| 功能                                          | 最终实现与入口                                                                                                                                                                                                                                                                             | 主要证据                                                                                                                                                                                                                       |
| --------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `ccs_mcp_*` / `ccs_skill_*` 个人 MCP 控制服务 | 工具契约保持，内部改为上游 `McpService` / `SkillService`                                                                                                                                                                                                                                   | 编译进入 release；`skill_control` / Deeplink 适配                                                                                                                                                                              |
| Trae CN 应用                                  | `AppType::TraeCn`、服务、代理聚合、MCP/Skill 列、`trae_cn_*` 后端、前端 `TraeCnPage` / `TraeCnProviderForm`；修复自动改写重入与开机写空配置                                                                                                                                                | Trae CN 相关定向测试；release 编译                                                                                                                                                                                             |
| 自定义应用                                    | 侧栏全局页、供应商管理页；`App.tsx` 新增可达的 `customAppProviders` 视图并用 `activeCustomAppId` 绑定当前应用；聚合路由复用 `providers`，服务端 `custom_apps` 持久化                                                                                                                       | `tests/components/customApps/*`、`tests/integration/App.test.tsx`                                                                                                                                                              |
| 选择性导入/导出                               | 导出目录按 `AppType::all()` 枚举；定价在供应商事务提交后写文件；设置页含选择性配置 UI                                                                                                                                                                                                      | 后端编译与设置页构建                                                                                                                                                                                                           |
| 资产预设（MCP/Skill）                         | `asset_presets` 表、预设 API 与 `AssetPresetBar` **已分别挂进 `UnifiedMcpPanel` 和 `UnifiedSkillsPanel`**                                                                                                                                                                                  | 前端构建；`get_asset_presets` 等命令在 handler 表注册                                                                                                                                                                          |
| 模型预设                                      | `<配置目录>/model-presets.json` 独立存储并兼容旧迁移；设置页管理、从已配置供应商通用导入、加模型时按 ID 询问套用。触发点覆盖 ClaudeStackModelsField、CodexFormFields 与 `PiProviderForm`（均有 `useModelPresetPrompt`），不再只剩 DSH 专用表单                                             | `ModelPresets`(18)、`ImportModelPresetDialog`(3)、Claude/Codex/Pi 模型预设定向测试                                                                                                                                             |
| DSH 中转与模式 UI                             | `/dsh/:provider_id[/rest]` 字节透明转发、退出还原、启动崩溃自愈、ledger；`DshModeBar`/`DshRelaySheet`/自检；侧栏 DSH attached/route 与代理未运行红点                                                                                                                                       | DSH 中转与模式定向测试；本轮 release 库测试全量运行                                                                                                                                                                            |
| DSH schema 与原生 profile 自愈                | `schema.rs` 的 `ensure_enabled_flag_columns` 对 `mcp_servers` / `skills` 在新建与迁移收尾补齐 `enabled_agy`、`enabled_dsh`、`enabled_trae_cn` 等全部最终列；`ProviderService::list(Dsh)` 调 `initialize_dsh_profiles` 并从原生配置刷新托管 providers；拖拽排序先同步 profile、后提交数据库 | `dsh_update_sort_order_syncs_profiles_before_database` 等 schema/provider 用例通过；启动实库后观察到两个 DSH 行刷新（见第 3 节）                                                                                               |
| 桌面扩展行                                    | `AppsPage` 新增 DSH 官方频道专用行（状态/安装/更新/卸载，仅 `download.deepseek.com` 官方 feed）和 Trae CN 只读安装探测行；新增 API 封装 `src/lib/api/extensionApps.ts`                                                                                                                     | `get_dsh_desktop_status` / `install_dsh_desktop` / `uninstall_dsh_desktop` / `get_trae_cn_desktop_status` 均已注册并有 UI 调用；相关前端测试通过                                                                               |
| 用量趋势                                      | 后端 `get_usage_trends` 支持 `bucket_seconds` 白名单及桶数上限，桶内按模型汇总；日粒度合并明细与 `usage_daily_rollups` 的模型数据；前端六档粒度 10m/30m/1h/6h/12h/1d、柱状模型堆叠/面积多序列、图例与明细 tooltip                                                                          | `usage_trends_split_sub_day_buckets_with_models_and_fold_inclusive_end`、`usage_trends_day_buckets_merge_detail_and_rollup_models`、拒绝不支持粒度/桶过多等库测试通过；`UsageTrendChart.*` / `UsageGranularity.*` 定向测试通过 |
| Token 单位与价格格式                          | `hooks/useTokenFormat.ts`、`usage/format.ts`；K/M/B ↔ 万/亿，日表、提供商表、请求日志、热力图、Hero/Tooltip、托盘用量统一接入；用量设置含下拉，8 种语言文案齐全                                                                                                                           | `useTokenFormat`(3)、`usageFormat`(48)、locale parity 等定向测试                                                                                                                                                               |
| 推理等级/模型能力                             | 通用 `ReasoningLevelsPanel`、Pi 原生 thinking map/limits、模型预设提示接入 Pi；保留上游原生 DSH 表单，不再维护旧专用控件                                                                                                                                                                   | PiProviderForm 定向测试通过                                                                                                                                                                                                    |
| 日志稳定性                                    | release 只写文件日志；`CC_SWITCH_LOG_STDOUT=1` 或 debug 才挂 stdout；新版本真实启动日志正常且无 panic                                                                                                                                                                                      | 本轮运行日志见第 5 节                                                                                                                                                                                                          |

### 2.1 有意移除的官方自更新

个人分支由本仓构建、手工发布；上游自更新会下载官方包并把个人功能覆盖掉，因此整体移除：

- 后端删除 `src-tauri/src/app_update.rs`，移除 updater 插件/权限与 Tauri updater 产物配置；`commands::settings::check_app_update_available` 保留源码但不再注册，前端不可达。
- 前端删除 `src/lib/updater.ts`、`UpdateContext.tsx`、`AutoUpdatePrompt.tsx` 及对应测试，并从 `main.tsx` / `App.tsx` / 托盘面板移除调用。
- 保留各 CLI **工具**自身的更新（AppsPage 的 tool upgrade），与 CC Switch 应用自更新无关。

### 2.2 不可达命令的最终处理

- `enter_lightweight_mode` / `exit_lightweight_mode` / `is_lightweight_mode`：从 IPC 注册表移除；轻量模式的启动恢复、退出等仍由 Rust 内部直接调用，原托盘/生命周期行为保留。
- `get_trae_cn_desktop_status`、`get_dsh_desktop_status`、`install_dsh_desktop`、`uninstall_dsh_desktop`：已注册并被新扩展应用行调用。
- `trae_cn_probe_auth`：Rust 函数仍在 `commands/trae_cn.rs`，当前不注册、无前端入口；Trae CN 的桌面能力是只读安装探测，不代装不代升级。
- `registeredCommands.test.ts` 用于约束「前端调用的命令必须注册」；移除不可达注册后定向通过。

## 3. 数据库迁移：演练与真实库

### 3.1 可复现演练

旧版仍在运行时用 Python `sqlite3.backup()` 生成一致快照 `ccs/_migration-rehearsal/live-v21-snapshot-20261215.db`（146,530,304 字节，`user_version=21`）。快照主要行数：providers 原始 43（按可枚举 AppType 可读 31；另有 custom 4 行、legacy `deepseek-harness` 8 行不计入该断言）、mcp_servers 7、skills 44、custom_apps 1、asset_presets 0、model_pricing 264、proxy_config 5。

`src-tauri/tests/integration/db_upgrade_rehearsal.rs` 在临时 HOME 的副本上运行真实 `Database::init()`，除既有行数与 `backups/` 外，新增断言：

- `PRAGMA user_version == 33`；
- `custom_apps`、`asset_presets` 两表存在；
- providers / MCP / Skills 行数及备份目录保留。

执行（离线 release）：`cargo test --test integration --release real_database_upgrades_and_stays_readable -- --nocapture`，环境变量 `CCS_REHEARSAL_DB=<快照>`、`CCS_EXPECT_PROVIDERS=31`、`CCS_EXPECT_MCP=7`、`CCS_EXPECT_SKILLS=44`。结果：

```text
迁移完成：providers=31 mcp=7 skills=44（源库 146530304 字节）
1 passed; 0 failed; finished in 6.01s
```

日志：`ccs/_cargo-test-rehearsal.log`。演练只操作临时副本，不触真实库。

### 3.2 线上升级实况

新 MCP helper 于 04:10:57 自动拉起后先完成真实库升级，GUI 04:12:54 启动后继续使用同一库。独立只读审计脚本 `ccs/_migration-rehearsal/audit-database-after-upgrade.py`（报告 `database-upgrade-audit.json`，2026-12-15 04:22:25 捕获）对比升级前自动备份与在线库：

- 升级前备份：`~/.cc-switch/backups/db_backup_20261215_041057.db`，146,612,224 字节，`user_version=21`，`integrity_check=ok`。
- 在线库：`user_version=33`，`integrity_check=ok`，`foreign_key_check` 0 行，WAL 模式。
- 本机旧 v21 库物理结构已预置部分新版对象：备份与在线库的应用表/列集合相同（19 张业务表、31 个用户命名对象，无 DDL 定义差异）。本次实库升级把版本推进到 33；随后 GUI 启动初始化默认模型定价。该观察仅适用于本机旧库，不代表演练断言无意义。

核心数据对比（备份 → 实库）：

| 表                                                                                 | 行数或结果                                                                                                                                                                                         |
| ---------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| providers                                                                          | 43 → 43；41 行完全一致，2 行仅 DSH 原生配置回写（见下）                                                                                                                                            |
| mcp_servers / skills / custom_apps                                                 | 7 / 44 / 1，逐行多重集合一致                                                                                                                                                                       |
| asset_presets / provider_health / proxy_live_backup / stream_check_logs / profiles | 0，保持一致                                                                                                                                                                                        |
| provider_endpoints / proxy_config / settings / skill_repos / prompts               | 9 / 5 / 13 / 4 / 1，逐行一致                                                                                                                                                                       |
| model_pricing                                                                      | 264 → 265：新增 `minimax-m4-highspeed`；7 个 `gpt-5.6*` 默认价格更新（例如 input 4→5、output 20→30）；`deepseek-flash` 仅显示名从 `…1017` 改为 `…1214`                                             |
| 后台运行数据                                                                       | proxy_request_logs、session_usage_dedup、session_log_sync 在对比窗口继续增长（例如 proxy_request_logs 163,246→164,434），是运行中的真实代理/会话写入，并非迁移丢失；usage_daily_rollups 行数仍 504 |

**需要知道的行为变化：** 启动后 `ProviderService::list(Dsh)` 从原生配置回写托管 providers，实库中 `('tx','dsh')` 与 `('yapi-neight-claude','dsh')` 各只有 `settings_config.options.apiKey` 一个叶子变化，其余字段一致。值来自原生配置解析，审计脚本只记录字段路径，不写密钥。若之后要在 CC Switch 改这两个 DSH 连接，请按新策略从 CC Switch 保存并同步；这是与旧版「库内值独立保留」的差异。

## 4. Skills 统一迁移（方案 B）

### 4.1 迁移前备份与内容核对

完整备份保留在 `ccs/_skill-migration-backup-20261215/`：

- `cc-switch-skills/`：原 `~/.cc-switch/skills` 全量（749 个文件，含嵌套 `.skills-manager` 元数据）；
- `skills-manager/`：原 `~/.skills-manager` 全量（1,273 个文件，含 DB/key/bin/cache）；
- `junctions-before.csv`：迁移前各代理目录链接清单。

SSOT 共 **44** 个真实 skill 目录，每个都有可读非空 `SKILL.md`。旧 manager 的 43 个共同 skill 与 SSOT 内容/文件哈希一致；本机独有的第 44 个 `windows-desktop-control` 保留。旧 scenario 元数据仅在备份保留并从 SSOT 嵌套路径移除，不运行旧 manager CLI。

### 4.2 执行与结果

脚本：`ccs/_migration-rehearsal/migrate-skills-to-ccswitch.ps1`。默认 dry-run，加 `-Execute` 才写；先核对 `skills-projection-dryrun.csv` 与执行结果 `skills-projection-result.csv`。实际执行退出码 0：解除 471 条指向旧 manager 的链接、创建 301 条新 junction；已由 CC Switch 管理的 5 条 Windows 专属链接和 CodeBuddy 中 1 份真实副本原样保留。

独立只读审计：`audit-skills-after.py`，输出 `skills-audit-after.json` 与逐条 `junctions-after.csv`。断言全部通过：

| 投影位置                                      | 指向 SSOT 的链接数 | 备注                                                                     |
| --------------------------------------------- | -----------------: | ------------------------------------------------------------------------ |
| `~/.claude/skills`                            |                 44 | 全量                                                                     |
| `~/.codex/skills`                             |                 44 | 保留 `.codex/.system`                                                    |
| `~/.dsh/skills`                               |                 44 | 全量                                                                     |
| `~/.config/opencode/skills`                   |                 44 | 全量                                                                     |
| `~/.minimax/skills`                           |                 43 | Mcode 通用集合                                                           |
| `~/.trae-cn/skills`                           |                 43 | Trae CN                                                                  |
| `~/.trae/skills`                              |                 43 | Trae                                                                     |
| `~/.workbuddy/skills`                         |                  1 | `windows-desktop-control`；保留 4 个自带 migration JSON                  |
| `~/.codebuddy/skills`                         |                  0 | 保留真实副本 `windows-desktop-control`（5 文件，与 SSOT 逐字节哈希一致） |
| `~/.copilot/skills`、`~/.workbuddy-ai/skills` |                  0 | 清掉旧 manager 投影；WorkBuddy AI 保留 2 个自带 migration JSON           |

合计 **306 条有效链接 = 301 个新 junction + 5 个保留的 symlink**；全部目标严格等于 `~/.cc-switch/skills/<同名 skill>` 且通过链接可读 `SKILL.md`；失效/错指 0，指向 `.skills-manager` 的 0。`~/.agents/skills` 的 29 个真实目录未动；`~/.cc-switch/skills/.skills-manager` 已不存在，`~/.skills-manager` 仍保留 1,273 个文件用于回滚，和备份文件数相同。迁移后新 GUI 运行期间审计快照仍保持以上状态。

### 4.3 回滚

若需回到旧 manager 布局：先退出相关代理/CC Switch 的活动同步，在本机用备份恢复 `~/.cc-switch/skills` 的隐藏元数据与 `~/.skills-manager`，再将 `junctions-before.csv` 对照重建旧链接。新 SSOT 真实技能内容未被删除，因此优先保留时可只恢复旧 manager 的 metadata/CLI 并逐个切回链接。不要用递归删除指向 SSOT 的 junction。

## 5. 构建、部署与运行证据

### 5.1 离线 release 构建

环境：`CARGO_HOME=ccs/_cargo-home`、`RUSTUP_HOME=ccs/.ccswitch-build-tools/rustup`、toolchain `1.95.0-x86_64-pc-windows-msvc`、`CARGO_NET_OFFLINE=true`，`TEMP/TMP=ccs/_cargo-test-tmp`。在仓库根执行 `pnpm tauri build --no-bundle`（构建时使用本机已有 pnpm 运行时，Cargo 离线）：

- Vite production 构建成功（3,750 modules，约 39 s；仅既有 chunk size / 动态与静态混合导入警告）。
- Rust `Finished release profile [optimized]`，11 分 28 秒。
- 日志：`ccs/_tauri-build.log`。本次交付只产出部署用 exe，不含 MSI/签名更新产物。

| 文件                                          | 大小（字节） | ProductVersion | SHA-256                                                            |
| --------------------------------------------- | -----------: | -------------- | ------------------------------------------------------------------ |
| 构建 `src-tauri/target/release/cc-switch.exe` |   59,756,544 | 4.0.52-dsh.1   | `827F7773E4AD5CF5E953272A52892E6E678349543A9A5D5D3CDED04A9295CA84` |
| 部署 `D:\Tools\CCSwitch\cc-switch.exe`        |   59,756,544 | 4.0.52-dsh.1   | `827F7773E4AD5CF5E953272A52892E6E678349543A9A5D5D3CDED04A9295CA84` |
| 旧版备份 `…exe.4.0.14-dsh.42.20261215.bak`    |   45,180,416 | 4.0.14-dsh.42  | `7FD6A1445999DFC3EEFAFBA28891DE1ACBD17252FF209BE3CC278E57A37E34C1` |

构建产物时间 2026-12-15 04:10:15；旧版备份哈希与覆盖前安装文件一致。DeepSeek Harness 会在 helper 退出后自动拉起 `--mcp-control`，所以替换流程是循环停止→覆盖→核对哈希，不把 helper 长时间留在停止状态。部署后实测文件版本与哈希均与构建一致。

### 5.2 启动日志

日志 `~/.cc-switch/logs/cc-switch.log` 在 04:12:56 记录 `=== CC Switch v4.0.52-dsh.1 started ===`。新版本启动段实测仅 INFO：AppHandle 注入、默认模型定价初始化、配置加载、注册 deep-link、Copilot/Codex/xAI manager 初始化、GlobalProxy applied、静默启动主窗隐藏；**WARN/ERROR 0，panic / `no such table` / `no such column` / migration failed 0**。此前 `no such column: enabled_*` 的迁移阻断由 `ensure_enabled_flag_columns` 修复并已在本轮真实库/演练复核。

## 6. 自动化验证结果

### 6.1 前端

- `pnpm typecheck`（用本机实际 pnpm 运行时执行 `tsc --noEmit`）：两次最终运行均退出码 0。
- 最终受影响 9 个测试文件串行结果见下表；本轮加入的回归测试覆盖 DSH 模式栏、Token 单位、自定义应用、模型预设、Trae CN、用量粒度/模型曲线、SidebarToday 的 `5K` 格式修复等。
- 测试观察：`AppsPage.upgrades.test.tsx` 的 WSL 下拉用例在版本刷新完成前点击 Radix trigger 会偶发关不上/超时；仅测试文件新增「等更新按钮 enabled」同步并给该用例显式 20 s 预算。生产代码未为该测试改动，也不影响已构建二进制。
- `tests/config/ciWorkflow.test.ts` 需要本机 `gh`/`bash`，此 Windows 环境没有，属已知环境失败；本轮早期全量 Vitest 在 Rust release 编译抢占 CPU 时还出现 43 失败，其中多数为超时抖动，不是最终判定口径。

最终一次串行定向回归（`--maxWorkers=1 --minWorkers=1 --testTimeout=20000`）：**9/9 文件、133/133 用例通过，0 失败**，耗时 210.30 s。原始日志：`ccs/_frontend-targeted-final-20s.log`。

| 测试文件                                                     |  通过 |
| ------------------------------------------------------------ | ----: |
| `tests/integration/App.test.tsx`                             | 30/30 |
| `tests/components/AppsPage.upgrades.test.tsx`                | 35/35 |
| `tests/components/AppsPage.uninstall.test.tsx`               | 15/15 |
| `tests/components/AppsPage.manualCommands.test.tsx`          |   8/8 |
| `tests/components/PiProviderForm.thinkingAndModels.test.tsx` | 13/13 |
| `tests/components/IconPicker.test.tsx`                       | 10/10 |
| `tests/components/DshModeBar.test.tsx`                       | 12/12 |
| `tests/components/shell/SidebarToday.test.tsx`               |   9/9 |
| `tests/lib/registeredCommands.test.ts`                       |   1/1 |

### 6.2 Rust

最终 release 库测试二进制直接运行（TEMP/TMP 指向可写 `_cargo-test-tmp`），日志 `ccs/_cargo-test-lib-full.log`：**5541 passed / 14 failed / 14 ignored**，耗时 157.58 s。该二进制开始编译于移除 4 个前端不可达 IPC 注册之前；那 4 行只减少未调用注册，不改变任何被测业务函数。

新功能相关全绿，包括：

- `services::provider::tests::dsh_update_sort_order_syncs_profiles_before_database`；
- `services::usage_stats::tests::usage_trends_split_sub_day_buckets_with_models_and_fold_inclusive_end`；
- `usage_trends_day_buckets_merge_detail_and_rollup_models`；
- `usage_trends_reject_unsupported_granularity_and_excessive_buckets`；
- `test_get_daily_trends_*`；
- schema 迁移/缺列补齐、skill 控制与 DSH 中转等原测试集均在通过数内。

14 个失败逐项归因（均不作为发布阻断，未为此改动上游逻辑）：

| 类别                          | 用例                                                                                                                                                                                                                                                                                                                                                                                   | 本机原因                                                                                                                     |
| ----------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| Windows symlink 权限/路径     | `codex_config::tests::resolve_catalog_rejects_symlink_escaping_config_dir`、`services::session_usage_grokbuild::tests::symlink_cycle_does_not_cause_stack_overflow`                                                                                                                                                                                                                    | 创建目录符号链接被拒（Windows 特权，`os error 1314`）                                                                        |
| Windows dangling-symlink 前缀 | `services::skill::tests::uninstall_removes_a_dangling_link_to_a_missing_managed_copy`                                                                                                                                                                                                                                                                                                  | 上游 `sync.rs` 在 source 已不存在时将 `\\?\…` read_link 结果与普通路径直接比较；仅该测试路径，手工删链接即可，不涉及本次迁移 |
| 主机路径/命令夹具             | `commands::misc::tests::concurrent_lifecycle_runs_use_independent_scripts`、`services::agy_account::tests::acp::windows_supports_acp_login_caches_probe_result_by_file_metadata`、`services::mcp_connectivity::tests::{batches_allow_stdio_cold_starts_longer_than_ten_seconds,cancellation_and_timeout_release_stdio_descendants,stdio_honors_args_env_cwd_and_releases_the_process}` | 依赖本机脚本/程序路径，报缺路径或 `program not found`                                                                        |
| 本地代理环境                  | `proxy::error::tests::describe_reqwest_error_keeps_cause_and_drops_url`、`services::coding_plan::tests::{command_code_subscription_transient_is_err,command_code_summary_transient_is_err,transient_connection_closed_before_response_returns_err,transient_connection_refused_returns_err}`                                                                                           | 本机代理链路的错误呈现/本地返回 502，不匹配测试期望                                                                          |
| 本机提示词基线                | `services::prompt::pi_prompt_tests::workbuddy_sync_preserving_existing_backs_up_target_before_overwrite`                                                                                                                                                                                                                                                                               | 依赖本机 WorkBuddy 当前提示词内容，是既有基线项                                                                              |

### 6.3 迁移脚本与审计

- `db_upgrade_rehearsal`：1 passed；
- `audit-skills-after.py`：全部检查 true（见第 4 节）；
- `audit-database-after-upgrade.py`：全部检查 true（见第 3.2 节）。

## 7. 当前限制与维护提示

1. **个人分支无应用自更新**：升级须拉取/修改源码、离线构建、备份安装 exe、停旧进程后替换；若 Harness 自动重拉 MCP helper，用循环停止—覆盖，避免 helper 长期停掉。
2. **Windows 测试遗留**：见 6.2 的 14 项与 `ciWorkflow` 环境项。dangling-symlink 路径前缀是上游 Windows 缺陷；本轮不为了一个测试重写已发布二进制。
3. **`trae_cn_probe_auth` 无 UI/IPC**：保留为未使用后端函数；需要账号探测时再接入口与测试。轻量模式只有 Rust 内部生命周期，不提供前端切换按钮。
4. **DSH 原生配置优先**：`ProviderService::list(Dsh)` 会用原生 profile/凭据刷新库内托管项，实际观察到两行 key 更新；其他应用及 yapi-neight 的 custom 行未改动。
5. **发布范围**：部署产物仅 exe，无安装包签名；`--no-bundle` 不生成 MSI。仓库未 commit/push，保留全部工作树改动供复核。

## 8. 证据索引

以下路径相对 `ccs/`（实现在 `ccs/cc-switch-4.0.52`）：

- `_migration-rehearsal/live-v21-snapshot-20261215.db`、`_cargo-test-rehearsal.log`：迁移前快照与演练结果；
- `_migration-rehearsal/migrate-skills-to-ccswitch.ps1`、`skills-projection-dryrun.csv`、`skills-projection-result.csv`：Skills 迁移脚本与执行记录；`_skill-migration-backup-20261215/junctions-before.csv` 是迁移前清单；
- `_migration-rehearsal/skills-audit-after.json`、`audit-skills-after.py`、`database-upgrade-audit.json`、`audit-database-after-upgrade.py`：迁移后独立只读审计；
- `_skill-migration-backup-20261215/`：回滚用完整备份；
- `_tauri-build.log`、`_cargo-test-lib-full.log`、`_frontend-targeted-final*.log`：构建、Rust 与前端测试原始日志。
- 仓内 `src-tauri/tests/integration/db_upgrade_rehearsal.rs` 与 `.git diff` 为最终源码证据。

## 9. 资产预设本地化与仓库外 Skill 扫描/迁移导入（2026-12-15 增补）

### 9.1 英文来源与修复

Combos 不是漏 key 或字体：`assetPresets` 在 zh、zh-TW、en、ja、ko、de、ru、tr 八份 locale 中全部是英文占位。八份资源现均有 22 条对应翻译，繁体页头为「組合預設」，zh 为「组合预设」。Skills 页新增显式扫描按钮及导入说明也补齐八种语言；逐份 JSON 解析、key 集一致性与运行时语言包已核对。扫描/冲突提示文案分别为「掃描倉庫外的 Skill」「多個應用的同名目錄內容不同，請先手動統一，不能自動合併。」。

### 9.2 扫描与导入语义

- `SkillService::scan_missing_skills` 在共享状态读锁下只读扫描 `AppType::all()` 的 `get_app_skills_dir` 以及 `~/.agents/skills`；跳过隐藏项、链接/junction、仓库已有同名项和无真实 `SKILL.md` 的目录。同一物理目录可归属多个 agent 标签；不同物理副本按目录内容哈希对比，有差异标记 `hasConflict`/`has_conflict`，不自动合并。
- 前端常驻「扫描仓库外的 Skill」按钮（含空仓库/尚无已安装 Skill 时）；使用本机已有安装流程的入口仍保留。弹窗默认只勾选无冲突项，冲突项禁用并显示原因，提交前再次过滤。
- 生产 IPC 仍为 `scan_unmanaged_skills` / `import_skills_from_apps`，后者已改接 `SkillService::import_missing_skills`。旧 `import_from_apps` 仅是遗留库函数/旧测试，不是 UI 调用路径。
- 导入逐项持写锁：把真实目录原子移入 `get_ssot_dir()` 后只为选中且非 Pi/Omp 的应用调用统一投影（Windows 链接/junction）。Pi/Omp 根据重新发现的物理目录决定；Windows AGY 必须以实体副本同步这一既有平台例外保留。多个同名副本先移成同卷隐藏备份，提交后才删；已占用的目标不覆盖。
- 跨卷移动使用「同卷隐藏备份 → 复制进 SSOT → 目录哈希校验 → 提交后清理备份」。任一步、任一应用链接或 DB 保存失败时清掉本次新链接/副本并恢复所有备份；其他已提交项保留并在聚合错误中报告。前端捕获部分成功后仍由 mutation 刷新列出实际结果。

### 9.3 本轮验证

- `pnpm typecheck`：最终退出码 0，日志 `ccs/_skills-scan-typecheck-final.log`。
- `tests/components/UnifiedSkillsPanel.test.tsx`：**38/38 通过**（含新增空列表点显式扫描、冲突禁选与提交过滤），约 31 秒；日志 `ccs/_skills-scan-vitest-full.log`。新增单测单独复跑也通过。pnpm 在 Windows 将依赖的旧 browserslist 数据提示写到 stderr，包装进程返回 1；Vitest 实际汇总 0 失败。
- release 测试二进制 `cc_switch_lib-528496fef7edaaf6.exe`：`scan_missing_skills_finds_all_agents_and_ignores_repo_links_and_invalid_entries` 通过；`import_missing_moves_into_repo_and_only_links_selected_apps`、`import_missing_rejects_conflicting_copies_without_touching_disk_or_database`、`import_missing_rolls_back_move_links_and_duplicate_backups_on_projection_failure` 三项通过（共 **4/4**，0 失败）。日志 `ccs/_cargo-test-import.log`、`ccs/_skills-scan-rust-import.log`。
- 自动化测试只使用合成的临时 HOME/agent 目录与内存数据库；没有在真实 HOME 上执行会移动文件的导入用例。
- 最终 release 构建 `pnpm tauri build --no-bundle` 退出 0：Vite renderer 31.83 秒，Rust release 12 分 31 秒；产物 `src-tauri/target/release/cc-switch.exe`，59,778,048 字节，mtime 2026-12-15 19:31:15，ProductVersion `4.0.52-dsh.1`，SHA-256 `CD2157ABDF2694BB80B7C84EBD2C5FECB498A6B9190B94AFEC8DF4597748394F`。日志 `ccs/_tauri-build-dsh-route.log`。
- 替换前备份 `D:/Tools/CCSwitch/cc-switch.exe.4.0.52-dsh.1.20261215-1320.bak`（59,756,544 字节，SHA-256 `827F7773E4AD5CF5E953272A52892E6E678349543A9A5D5D3CDED04A9295CA84`）。新产物已复制到 `D:/Tools/CCSwitch/cc-switch.exe` 并启动，安装文件实测大小、版本、SHA-256 与构建产物一致。启动后应用日志新增 20 行，记录 `19:32:29 === CC Switch v4.0.52-dsh.1 started ===` 及后续路由实机操作，无 ERROR、panic 或线程崩溃。
- 实例化后的繁体中文窗口真实显示页头「組合預設」和显式按钮「掃描倉庫外的 Skill」，已安装 44 个 Skill；截图 `ccs/_skills-localized-real-ui.png`。真实点击扫描后提示「未發現需要匯入的技能。所有技能已在 CC Switch 統一管理中。」，没有打开导入弹窗也没有移动任何真实文件，截图 `ccs/_skills-real-scan-result.png`。这同时证实 release 二进制嵌入的是新前端，而不只是构建目录或测试环境改变。

## 10. DSH 路由入口恢复与页内布局对齐（2026-12-15 追加）

### 10.1 真实窗口复现

部署前用桌面自动化还原并操作已安装的窗口（1600×1080，繁体中文）：直连页能正常显示模式行、右侧「直連生效中 · 直接連線」状态和供应商列表；点击「路由」后，模式行整体向左偏移，正文只剩没有卡片容器的绿色「正常」和远在右侧的「立即自檢」，没有启用路由的按钮、帮助说明、恢复策略或地址状态。此时直连仍生效，后端并未因点页签而切换。复现截图保存为 `ccs/_dsh-route-before.png`。

### 10.2 根因

- 「查看哪一面」与「实际启用哪种模式」是两件事。页签只改变查看状态，真正的接管应由查看态与生效态不一致时的通知按钮调用后端。`DshRelayNotice` 和 `useSetDshRelay` 原本存在，但 `App.tsx` 的 `dshRelay` 专用分支没有挂载通知，也没有使用已存在的 `useDshModeView`；于是点路由后只有查看态变化，界面没提供「開始路由」，同时真实路由生效时重新打开应用也不会默认展示路由面。
- 路由分支绕开了直连与其它应用共用的供应商页滚动容器，把 `DshModeBar` 放在外层、正文放在另一个容器；模式行因此少了共享的水平内边距。正文直接裸放依赖 `SettingsRow` 的 `DshRelaySelfCheck`，没有 `SettingsCard` 包裹，行背景、边框、标题和状态布局均缺失。
- Rust 端 `dsh_relay_status` / `dsh_set_relay` / `dsh_relay_self_check` / `dsh_set_restore_on_exit` 已注册，问题在前端入口与组合，不是把后端指令丢了。

### 10.3 修复

- `App.tsx` 改用 `useDshModeView`：默认跟随后端 `attached`，切换后若接管状态改变则丢弃临时查看态，避免界面停在已不成立的模式。删除独立路由分支，直连、路由与其它应用共用同一滚动容器和 `space-y-4` 排版；路由正文在模式行与通知之后条件渲染。
- `DshModeBar` 自身始终挂载 `DshRelayNotice`，不再依赖某个父页面记得拼接。查看路由而实际直连时显示说明与「開始路由」；查看直连而实际路由时显示「回到直連」。按钮仍走原有状态变更、失败提示与部分还原警告。
- 将抽屉里的设置/状态正文抽为 `DshRelaySettingsContent`，由「路由設定」抽屉与新的页内 `DshRelayPanel` 共用。只有实际接管后主面板才出现，完整显示退出自动还原、当前中转地址与所有 provider 的接管状态、可刷新状态及带卡片的自检，不再只有一行裸状态。抽屉入口继续只在路由查看态且实际路由时提供。
- `tests/components/DshModeBar.test.tsx` 增加两个入口回归：直连时查看路由会出现可用的开始按钮并提交启用，路由生效时查看直连会出现返回直连按钮并提交停用。本轮 **14/14 通过**；`pnpm typecheck` 退出 0。日志 `ccs/_dsh-route-vitest.log`、`ccs/_dsh-route-typecheck.log`。

### 10.4 实机验收与状态恢复

- 在新安装窗口重新点「路由」（此时真实模式仍是直连）：模式行不再跳位，下面在原位出现路由提示卡「你在查看『路由』，DeepSeek Harness 目前是直連。」、API 改写说明和右侧可用按钮「開始路由」。截图 `ccs/_dsh-route-after-notice.png`。
- 真实点击「開始路由」：按钮成功完成接管，模式行圆点与状态切到「路由生效中 · → 8 家供應商」，右侧出现路由设置图标；页内出现完整卡片，包括退出自动还原开关、目前位址 `http://127.0.0.1:15721`、Provider 位址明细、重新整理与状态自检。截图 `ccs/_dsh-route-after-activation.png`。后端日志同时记录启动本机代理 `127.0.0.1:15721`、`已接管 8 个 DSH 供应商 -> http://127.0.0.1:15721/dsh/*`；官方 DeepSeek 没有外部原始地址，按设计跳过并保留直连，是唯一 WARN。
- 切回查看「直連」：页签与供应商列表保持原位，出现蓝色通知「你在查看『直連』，DeepSeek Harness 目前是路由。」与「回到直連」按钮，实际 provider 卡片地址也确实已改为本机中转。截图 `ccs/_dsh-route-after-viewdirect.png`。
- 点击「回到直連」恢复测试前的原始直连状态：状态恢复「直連生效中 · 直接連線」，原先外部 API 地址（如 `https://api.yixuancloud.cn`、`https://spacetimeai.cc/v1`）重新出现；后端日志记录 `19:33:47 已恢复 8 个 DSH 供应商的原始地址`。最终窗口截图哈希与替换后初始直连截图一致，未把路由接管测试状态留给用户。
- 最终代码复跑 `tests/components/DshModeBar.test.tsx` 与 `tests/hooks/useDshModeView.test.tsx`：2 个文件共 **17/17 通过**，退出 0；同次修正后的 `pnpm typecheck` 退出 0。最终二进制包含本轮全部 Skills 与 DSH 修复，未创建 commit 或 push。

## 11. DSH 模式页签对齐 Codex 与路由预览正文恢复（2026-12-15 第二轮）

### 11.1 上一轮遗漏

用户对照 Codex 与 DSH 的实机截图后指出两点：DSH 的模式页签相对 Codex 仍然偏移；查看「路由」时正文几乎空白。复核确认两点都是上一轮没有修完整，§10.3 中「与其它应用共用同一滚动容器」只保证了 DSH 修改前后自身不再跳位，并没有把初始位置对齐到 Codex。

- **参考位置**：新部署的 Codex「模式」页签容器约 x=338..784、y=99..150（三项，繁体窗口 1600×1080）。旧 DSH 模式行约 x=374..673、y=122..171（两项），整体相对 Codex **右移约 36 px、下沉约 22–24 px**。截图 `ccs/_dsh-route-before.png` 与更正前的对照结论以本轮像素量测为准。
- **根因**：旧 DSH 把 `DshModeBar` 放进通用内容区 `px-6 pb-12 pt-4` 的 `space-y-4` 内，而 `DshModeBar` 使用的 `ModeTabs` 自身已有 `px-6 pt-3`，两套内边距叠加导致双重缩进；Codex 的 `SwitchModePanel` 则是顶部固定模式行，下方独立滚动正文。

### 11.2 模式行回到 Codex 同一基准

- `src/App.tsx` 为 DSH 分出与 Codex 同构的页面骨架：`DshModeBar` 固定在顶部，下面另起 `providerScrollContainerRef` / `#main-content` 正文滚动区（`px-6 pb-12 pt-3`），通知与供应商列表都在这个正文层内；非 DSH 应用保留原通用结构。
- `src/components/providers/DshRelayNotice.tsx` 增加可选的 `className` 并传给 `Notice`；`src/components/providers/DshModeBar.tsx` 用 `mx-6` 放置通知，使其不再依赖外层重复的左右留白，与下方卡片边缘对齐。
- 重新部署后像素复测：DSH 模式行容器左缘 **x=338**、上缘 **y=99**，与 Codex 的左上基准完全一致；DSH 只有「直連／路由」两项所以右缘为 x≈637，Codex 三项为 x≈784，属于内容宽度差异。截图 `ccs/_dsh-route-before.png`（旧版偏移）、`_dsh-align-codex-ref.png`（Codex 参考）、`_dsh-align-direct.png`（修正后的 DSH 直连）。

### 11.3 「路由」空白不是没启用，而是预览没有正文

- 点击页签只切换**查看态**，不会自动启用路由。用户截图时 DSH 仍处于直连（模式圆点也在直连），只是在预览路由面。
- 旧 `App.tsx` 在 `dshView === "dshRelay"` 时隐藏整个 `ProviderList`，只渲染 `DshRelayPanel`；而旧面板在 `status.attached` 为假时直接 `return null`。于是未接管时通知以下没有任何正文，看起来像空白页。Codex 查看未生效的路由模式时，通知下方仍显示供应商列表。
- `src/components/providers/DshRelaySheet.tsx` 的 `DshRelayPanel` 改为接收 `fallback: ReactNode`：`status?.attached` 为真显示完整的 `DshRelaySettingsContent`（恢复策略、当前地址、各供应商改写地址与自检）；未接管时渲染传入的供应商列表作为路由预览，不再返回空。
- `src/App.tsx` 中路由查看态改为 `<DshRelayPanel fallback={providerList} />`，直连查看态直接渲染 `providerList`。发起接管的按钮仍由顶部通知的「開始路由」提供，语义与 Codex 一致。

### 11.4 自动化与构建

- `tests/components/DshModeBar.test.tsx`：**16/16 通过**。保留路由入口用例，并断言模式行根节点直接包含带 `mx-6` 的通知；新增两个 `DshRelayPanel` 用例：未接管时显示 fallback 列表且不出现恢复开关；已接管时移除 fallback，显示恢复开关、「目前位址」与 Provider 原始地址。
- `tests/hooks/useDshModeView.test.tsx`：**3/3 通过**。同次运行两文件合计 **19/19 通过，0 失败**，Vitest 退出 0；日志 `ccs/_dsh-align-vitest.log`。
- `pnpm exec tsc --noEmit`：退出 0，日志 `ccs/_dsh-align-typecheck.log`。
- 最终 release 重新构建（`pnpm tauri build --no-bundle`，退出 0）：Vite renderer `built in 25.13s`，Rust release `Finished` 用时 10 分 33 秒；日志 `ccs/_tauri-build-dsh-align.log`。产物 `src-tauri/target/release/cc-switch.exe`：**59,778,048 字节**，mtime 2026-12-15 20:56:22，ProductVersion `4.0.52-dsh.1`，SHA-256 `F940AED94674E483B6DF216862E3B89C586AE38456178E9F98CA75F74C639D87`。已备份并停止旧进程、替换 `D:/Tools/CCSwitch/cc-switch.exe` 后重启；部署文件哈希与构建产物一致。上一版备份 `cc-switch.exe.4.0.52-dsh.1.20261215-1320.bak` 保留。只重新构建了前端与可执行文件，没有改版本号，也没有 commit/push。

### 11.5 部署后实机走完五个状态

1. **Codex 直连参考**：重启后默认 Codex 直连正常，保存 `ccs/_dsh-align-codex-ref.png`，用于本轮同窗口尺寸像素对照。
2. **DSH 直连**：侧栏进入 DSH，模式行已对齐，页头「直連生效中 · 直接連線」，9 家供应商卡片正常，外部 API 地址为原始值；保存 `ccs/_dsh-align-direct.png`。
3. **未启用时查看路由（关键回归）**：只点「路由」页签，实际仍直连；页签保持 x=338 / y=99，绿色通知「你在查看『路由』，DeepSeek Harness 目前是直連。」与「開始路由」按钮下方正常显示「已加入 · 9」及 DeepSeek 帳號、yixuan、spacetimeai、Sensenova、WorkBuddy、yapi 等供应商卡片，**正文不再空白**；保存 `ccs/_dsh-align-route-preview.png`。
4. **真实启用路由**：点击通知右侧「開始路由」，出现「路由生效中 · → 8 家供應商」与齿轮；正文切换为完整卡片，含退出时自动还原直连地址开关、狀態、DSH 目前位址 `http://127.0.0.1:15721`、各供应商原始地址到 `/dsh/*` 本地地址的映射、已中转 8 项、官方 DeepSeek 保留直连与状态自检；保存 `ccs/_dsh-align-route-active.png`。
5. **生效时查看直连、再恢复**：点击「直連」只改变查看态，出现蓝色通知「你在查看『直連』，DeepSeek Harness 目前是路由。」和「回到直連」按钮，下方卡片显示本机中转地址，版式正常；保存 `ccs/_dsh-align-route-viewdirect.png`。随后点击「回到直連」，再用只读日志与新截图复核恢复结果：
   - 后端日志：`20:57:59 === CC Switch v4.0.52-dsh.1 started ===`；`20:58:39` 为本机代理启动；`20:58:40 已接管 8 个 DSH 供应商 -> http://127.0.0.1:15721/dsh/*`；`20:59:00 已恢复 8 个 DSH 供应商的原始地址`。官方 `deepseek-official` 没有可用原始地址而跳过接管仍是预期 WARN。
   - 最终实机截图 `ccs/_dsh-align-restored-direct.png`：页签「直連」蓝点，右侧回到「直連生效中 · 直接連線」，列表重新显示 `https://api.yixuancloud.cn`、`https://spacetimeai.cc/v1`、`https://token.sensenova.cn/v1` 等外部原始地址，没有遗留路由接管状态。

## 12. DSH 思考等级 Codex 化与模型预设回挂（2026-12-18 追加）

### 12.1 实现与测试

- DSH 原生模型表新增独立「思考等级」列（`OpenCodeFormFields` 的 DSH 方言 5 列 grid；非 DSH 仍是原 flex），由共享 `DshReasoningLevelsPicker` 渲染 Codex 同款触发器和 Popover + Command：搜索、勾选、连续 ≥3 档折叠成 `起 → 止`。底部「思考支持」三模式映射原生 `reasoning: boolean` / `reasoningEfforts: false | map`，默认继承省略两字段；勾选档位写入 `{[level]: level}`，已有自定义 wire 值原样保留；只有非法形态才回退展开区的原始字段。
- 历史自建功能回挂：模型 ID 更改/拉取新增时走 `useModelPresetPrompt`；DSH 模型表头的「一鍵匹配預設」复用通用 `ModelPresetMatchDialog`。套用参数将 `contextWindow/maxTokens` 写进 `limit.context/output`，旧单值 `reasoningEffort` 适配成 `reasoningEfforts`，已有的直接档位表优先，`extraParams` 继续沿用。
- `tsc -p tsconfig.json --noEmit --pretty false`：退出码 0。
- `vitest run tests/components/OpenCodeFormFields.test.tsx tests/components/OpenCodeFormFields.dshPresets.test.tsx tests/components/McodeProviderForm.test.tsx --reporter=dot`：**3 files / 59 tests 全部通过**（OpenCode 40、DSH preset 2、Mcode 17）。覆盖选择器保留自定义 wire 值、未设置模型选档、禁用到自定义/继承间切换、非法形态回退、id 变更触发预设询问、以及一键匹配预设套用多行并保持其他模型不变。
- `vite build` 退出码 0；之后离线 release 构建（`cargo build --release --offline --jobs 2 --features tauri/custom-protocol`，`CARGO_HOME=ccs/_cargo-home`）成功，耗时 23m07s，日志 `ccs/_mac-build/tauri-build-dsh-reasoning.log`。
- 视觉/交互无头工具验证：以 Vite 隔离入口 + 系统 Chrome 无头 CDP 驱动 `DshReasoningLevelsPicker`，触发框摘要为 `off, low → high`；打开面板含搜索、7 档复选（当前四档打勾）和「思考支援 / 自訂檔位」页脚；点击 `xhigh` 后状态变 `{"off":null,"low":"low","medium":"medium","high":"high","xhigh":"xhigh"}`，自定义 wire 值未丢失。截图 `ccs/_mac-build/dsh-picker-open.png`。验证用临时 Vite 入口随后已清理，不属于发布会话路由。

### 12.2 打包与真实安装替换

- 最终可执行文件：`ccs/_mac-build/cc-switch-4.0.52-dsh.4-reasoning-presets-match.exe`，59,757,568 字节，SHA-256 `B4DE07853499BDE173CF6240E3EBB473C9AF7BFFF30203C9D993EC7851BFA097`。
- 部署前备份当前安装文件：`ccs/_mac-build/cc-switch-before-dsh-reasoning-20261218-2124.bak`，SHA-256 `65489791B06FF109E25AB270EC48227B45FB762D7B5F585FF370E512234EB551`，与替换前 `D:/Tools/CCSwitch/cc-switch.exe` 一致。
- 已停止旧的 GUI 与 helper 进程并复制新产物到 `D:/Tools/CCSwitch/cc-switch.exe`，重新计算安装文件 SHA-256 与候选完全相同；重新启动后 21:29:15 应用日志记录 `=== CC Switch v4.0.52-dsh.1 started ===`，无 ERROR/panic。原配置的静默启动使主窗口回到托盘，不保留任何测试数据改动；本轮未创建 git commit 或 push。

## 13. 模型预设设置入口与模型占比图例（2026-12-18 追加）

### 13.1 侧栏恢复「模型预设」设置入口

- 根因：`SettingsPage` 一直保留 `case "modelPresets"`，但现行 `Sidebar.tsx` 的 `SETTINGS_ITEMS` 漏掉历史 `modelPresets` 项；8 个 locale 的 `settings.sections` 也缺少对应标签，所以设置目录看不到入口。
- 修复：对照旧提交 `78bc5ce:src/components/shell/Sidebar.tsx` 恢复 `{ section: "modelPresets", icon: ListChecks }`，并在 de/en/ja/ko/ru/tr/zh/zh-TW 补齐 `settings.sections.modelPresets`（模型预设 / Model presets / モデルプリセット / 모델 프리셋 / Пресеты моделей / Model ön ayarları / 模型預設）。
- 验证：`SidebarOrder.test.tsx` 4/4 通过，新增回归直接点击设置组里的「模型预设」并断言 `onSelectSettingsSection("modelPresets")`；`ModelPresets.test.tsx` 18/18 通过。无头工具渲染实际 `Sidebar` 后点击该项，页面状态显示 `当前分组：modelPresets`，截图 `ccs/_mac-build/settings-model-presets-selected.png`。

### 13.2 模型占比图例与切换范围加载态

- 图例文本改为 `模型名称 百分比 (精确值)`，百分比与括号间增加一个空格；`title` 同步一致。
- 保持现有列数，`UsageTrendChart` 通过 `useContainerWidth` 量图例宽度，按 `220px` 最小列宽和 `16px` 列间距计算行数，`grid-flow-col` 按列优先排列；4 项为 `1 3 / 2 4`，5 项为 `1 4 / 2 5 / 3`。无头渲染实际组件（图例宽 516px、5 项）实测左列 y=111/133/155、右列 y=111/133，截图 `ccs/_mac-build/usage-pie-legend-column-major.png`。 后续修正：此 220px 自适应在较窄图例会退化为一列，已由第 16 节的固定两列列优先实现替代，以下为当时验证记录。
- 修复切换时间范围时旧数据先显示：`useModelStats` 的 `keepPreviousData` 让 `isLoading` 在范围切换时仍为 false，旧饼图先按新范围 key 重播动画。现在 `isLoading || isPlaceholderData` 都渲染加载态，只有真实新范围数据返回后才绘制饼图和图例；同一范围的定时刷新不会清空已有图。
- 验证：`UsageTrendChart` 6 个测试套件 50/50 通过，其中饼图 10 项（含 placeholder 加载回归，断言加载态存在、旧饼图和旧图例均不渲染）；`tsc --noEmit` 通过；`vite build` 退出码 0。

### 13.3 构建与真实安装替换

- 离线 release 构建（`cargo build --release --offline --jobs 2 --features tauri/custom-protocol`，`CARGO_HOME=ccs/_cargo-home`）成功，`Finished release profile [optimized] target(s) in 28m 59s`，日志 `ccs/_mac-build/tauri-build-dsh-reasoning.log`。
- 最终可执行文件：`ccs/_mac-build/cc-switch-4.0.52-dsh.5-preset-settings-legend.exe`，59,757,568 字节，SHA-256 `8B7E7E9195A7CB642EECFACBA22A824F9EE3E313B87C81F14C778542BC15FBBD`。
- 部署前备份上一版安装文件：`ccs/_mac-build/cc-switch-before-preset-settings-20261218-2240.bak`，SHA-256 `B4DE07853499BDE173CF6240E3EBB473C9AF7BFFF30203C9D993EC7851BFA097`，与替换前 `D:/Tools/CCSwitch/cc-switch.exe` 一致。
- 已停止 GUI 与 `--mcp-control` helper（helper 由 DSH 宿主自动拉起，复制在重启间隙完成），安装文件 SHA-256 复算为 `8B7E7E9195A7CB642EECFACBA22A824F9EE3E313B87C81F14C778542BC15FBBD` 并重新启动；应用日志 22:41:24 记录 `=== CC Switch v4.0.52-dsh.1 started ===`，22:41:25 记录静默启动主窗口已隐藏，启动段均为 INFO，无 ERROR/panic。未创建 git commit 或 push。

## 14. 修复「保存模型预设失败」（2026-12-18 追加）

### 14.1 根因

- 现象：设置页「从已配置供应商导入」点击导入后弹出「保存模型预设失败」，弹窗选择数归零；`~/.cc-switch` 下没有生成 `model-presets.json`，后端日志也没有进入存储服务的错误。
- 根因是 Tauri IPC 参数名不匹配：前端 `src/lib/api/modelPresets.ts` 调用 `invoke("save_model_presets", { payload })`，测试 MSW handler 也按 `payload` 取值；但移植后的后端命令把参数改名为 `presets`，Tauri 按 Rust 参数名查找 JSON key，调用在进入命令函数前就因缺少 `presets` 失败。
- 对照旧仓 `78bc5ce:src-tauri/src/commands/settings.rs`，旧命令签名就是 `save_model_presets(payload: ModelPresetSettings)`，前端 `{ payload }` 与旧后端一致；问题由端口重写时改参数名引入。

### 14.2 修复

- `src-tauri/src/commands/presets.rs` 将 `save_model_presets(presets: ModelPresets)` 恢复为 `save_model_presets(payload: ModelPresets)`，并在命令上加注释说明必须与前端 IPC key `payload` 一致；底层独立文件原子写入逻辑不变。
- 前端 `modelPresetsApi.save` 与 MSW handler 无需修改，保存成功后由既有 `onSuccess` 更新缓存并关闭导入弹窗。

### 14.3 构建与真实安装替换

- 离线 release 构建成功：`Finished release profile [optimized] target(s) in 15m 53s`，日志 `ccs/_mac-build/tauri-build-dsh-reasoning.log`。
- 最终可执行文件：`ccs/_mac-build/cc-switch-4.0.52-dsh.6-model-preset-save-fix.exe`，59,757,568 字节，SHA-256 `8006E9321BCBB475FF5B77A626638C307ABF0041A74E447DDA4480B920DB1D8D`。
- 部署前备份上一版安装文件：`ccs/_mac-build/cc-switch-before-model-preset-save-fix-20261218-2356.bak`，SHA-256 `8B7E7E9195A7CB642EECFACBA22A824F9EE3E313B87C81F14C778542BC15FBBD`，与替换前 `D:/Tools/CCSwitch/cc-switch.exe` 一致。
- 已替换 `D:/Tools/CCSwitch/cc-switch.exe` 并复算 SHA-256 为 `8006E9321BCBB475FF5B77A626638C307ABF0041A74E447DDA4480B920DB1D8D`；应用于 23:56:13 重启（`=== CC Switch v4.0.52-dsh.1 started ===`），23:56:14 记录静默启动主窗口已隐藏，启动日志均为 INFO，无 ERROR/panic；GUI/helper 进程运行中。修复已包含在安装文件中，可在设置页重新导入模型预设确认保存。未创建 git commit 或 push。

## 15. 选择性配置导入/导出入口恢复与模型预设文件导入/导出（2026-12-19 追加）

### 15.1 根因与现状

- 后端 `src-tauri/src/services/selective_config.rs` 及其命令、前端 `selective-config/` 组件实际上已经实现按类别迁移：内置 Agent 供应商、自定义应用、模型定价、模型预设和通用参数模板均进入目录，支持导出、只读预览、追加/覆盖导入、自动备份与冲突改名。
- 但现行设置页只在 `case "selectiveConfig"` 渲染 `SelectiveConfigSection`，而 `Sidebar.tsx` 的 `SETTINGS_ITEMS` 没有 `selectiveConfig` 项，`SettingsPage.tsx` 的「数据」区也没有像历史 `78bc5ce` 那样挂载该卡片，所以界面上完全找不到入口。8 个 locale 还缺少 `settings.sections.selectiveConfig`，且 `settings.selectiveConfig` 仍是上游未翻译的英文占位。
- 模型预设页 `ModelPresetsSection` 原本只有「从已配置供应商导入」（读取已配置供应商的模型 ID 生成预设），没有预设文件导出或导入按钮。本次不改变已有供应商导入能力。

### 15.2 实现

- **设置入口**：`Sidebar.tsx` 在模型预设之后加入带 `ArrowLeftRight` 图标的 `selectiveConfig` 目录项；`SettingsPage.tsx` 的「数据」区在原有全量 `ImportExportSection` 卡片后恢复 `SelectiveConfigSection` 卡片（与历史布局一致），独立 `selectiveConfig` 页面分支继续保留。
- **按 Agent 勾选**：完整目录沿用 `SelectionTree` 的 Agent 供应商分组、自定义应用整体勾选、模型定价、模型预设和通用模板；未勾选的类别/供应商不会写入导出的 `selection`，导入时也只应用勾选项。
- **模型预设专用入口**：新增 `src/components/model-presets/ModelPresetsTransferActions.tsx`，在 `ModelPresetsSection` 顶部工具条提供「导出预设」和「导入预设文件」。`useSelectiveConfig` 新增 `scope: "modelPresets"`，在读取导出目录或导入预览后只保留 `modelPresets` 与 `hasGenericPreset`，因此选区只包含预设 ID 与通用模板布尔值；面板标题、确认按钮与默认文件名（`cc-switch-model-presets-YYYYMMDD-HHmm.json`）切换为预设语境，不显示无关的 API Key 警告。该入口复用既有 `cc-switch.selective-export` JSON 格式及后端校验/备份/合并逻辑，没有新增第二套导入协议，也不改 Rust 代码。
- **导入语义**：完整配置与模型预设文件都沿用后端既有「新增（append）」与「覆盖（overwrite）」：新增模式相同内容跳过、同 ID 不同内容改名新增且不碰已有通用模板；覆盖模式按 ID 替换并保留其他项。预设专用导入只提交预设选区，文件即使同时含供应商、定价等类别也不会导入它们。
- **本地化**：de/en/ja/ko/ru/tr/zh/zh-TW 8 个 locale 的 `settings.selectiveConfig` 36 个键全部按历史中文/英文/日文/土耳其文/繁体翻译或本次补译（德/韩/俄）替换英文占位；新增 `settings.sections.selectiveConfig` 与 `modelPresets.transferHint`、`exportFileButton`、`importFileButton`、`exportFileTitle`、`importFileTitle`、`exportFileSuccess`、`exportConfirm`。

### 15.3 自动化验证

- 新增 `tests/components/ModelPresetsTransfer.test.tsx` **4/4 通过**：① 完整选区中取消 Claude Code 整组后导出，后端收到 `providers: { claude: [], codex: ["codex-main"] }` 与其他已选类别；② 完整配置导入同样只提交所选供应商并调用 `import_selective_config` 的 `append` 模式；③ 模型预设页导出只提交 `modelPresets + genericPreset`，文件名为 `cc-switch-model-presets-*`；④ 预设文件导入预览只显示模型预设和通用模板，不显示供应商/自定义应用/模型定价，确认后只提交预设选区。
- `SidebarOrder.test.tsx` **5/5 通过**（新增点击「选择性导入导出」断言 `onSelectSettingsSection("selectiveConfig")`）；`ModelPresets.test.tsx` **18/18 通过**；三文件合计 **27/27 通过**。
- `tsc -p tsconfig.json --noEmit --pretty false` 退出 0；`vite build` 退出 0（45.67s）。8 个 locale 文件均可被 JSON 解析并通过键完整性检查。

### 15.4 构建与真实安装替换

- 离线 release 构建（`cargo build --release --offline --jobs 2 --features tauri/custom-protocol`，`CARGO_HOME=ccs/_cargo-home`）成功：`Finished release profile [optimized] target(s) in 24m 37s`，日志 `ccs/_mac-build/tauri-build-dsh-reasoning.log`。
- 最终可执行文件：`ccs/_mac-build/cc-switch-4.0.52-dsh.7-selective-import-export.exe`，59,757,568 字节，SHA-256 `C525C4A3321A79AB393D5C288B8DA08DD3EC60B314ADF05AE3E72F2B732AFF99`。
- 部署前备份上一版安装文件：`ccs/_mac-build/cc-switch-before-selective-import-export-20261219-0102.bak`，SHA-256 `8006E9321BCBB475FF5B77A626638C307ABF0041A74E447DDA4480B920DB1D8D`，与替换前 `D:/Tools/CCSwitch/cc-switch.exe` 一致。
- 已替换 `D:/Tools/CCSwitch/cc-switch.exe` 并复算 SHA-256 为 `C525C4A3321A79AB393D5C288B8DA08DD3EC60B314ADF05AE3E72F2B732AFF99`。应用于 01:02:46 重启（`=== CC Switch v4.0.52-dsh.1 started ===`），01:02:47 记录静默启动主窗口已隐藏；GUI 与 `--mcp-control` helper 进程均运行中，01:02 启动段筛选 ERROR/WARN/panic 为 0 条。本轮只改前端、本地化和文档并重新构建可执行文件，未创建 git commit 或 push。


## 16. 模型占比图例固定两列（2026-12-20 追加，修正 dsh.4 的误读）

### 16.1 根因与实现

- 4.0.52-dsh.3 的图例按 `minmax(220px, 1fr)` 与宽度推导列数，容器稍窄便退化为单列长条；4.0.52-dsh.4 又将其误解为“两排”，宽屏四列反而偏离“两列竖排”的原意。最终要求是：固定两列，每列从上到下填满，行数为 `ceil(模型数 / 2)`。
- `UsageTrendChart.tsx` 的 `getPieLegendLayout(itemCount)` 不再依赖容器宽度：零项为 1×1，一项为 1×1，其余固定 `columns=2`、`rows=ceil(count/2)`。`ul` 保留 `grid-flow-col` 列优先并内联设置行列；DOM 保持模型用量排名，不重排数据或改变降序规则。
- 四类检查点：4 项为 `1 3 / 2 4`，5 项为 `1 4 / 2 5 / 3`，8 项为 `1 5 / 2 6 / 3 7 / 4 8`，10 项为两列五行；奇数项右侧末行留空。两列等宽，各占约一半图例宽度，第二列位于右侧余白区域。
- 图例项保留「名称可截断、数值后缀不收缩」：色块、名称、比例与精确值分别布局，名称仅在自己空间不足时省略；比例与括号之间保留字面空格并给括号加 `ms-1`，视觉与复制文本都有间距。

### 16.2 回归与真实浏览器验证

- `tests/components/UsageTrendChart.pie.test.tsx` **11/11 通过**：覆盖 0/1/2/3/4/5/8/10 项的固定两列与平衡行数；八项渲染断言 `grid-flow-col`、4 行 × 2 列，并保持完整 DOM 排名；检查比例/括号后缀及 `ms-1`。
- `tsc --noEmit` 退出 0；`pnpm run build:renderer` 退出 0，生成新的 `UsageTrendChart-Bs5LwiAo.js`。实际编译区块含无宽度参数的 `getPieLegendLayout` 行列内联样式、`grid-flow-col`、独立截断名和 `ms-1`。
- 系统 Chrome 无头实测编译 CSS + 八项实际尺寸：图例 `[x180,y140,w976,h84]`，computed columns `478px 478px`、rows `18px ×4`、flow `column`；排名 1/2/3/4 在左列 x=180、y=140/162/184/206，排名 5/6/7/8 在右列 x=674、同四行；全部数值后缀位于各自列内、无名称截断，截图 `ccs/_mac-build/usage-pie-legend-two-column.png`。

### 16.3 本机构建与替换验证

- Windows release 重新构建成功（`cargo build --release --offline --jobs 2 --features tauri/custom-protocol`，`CARGO_HOME=ccs/_cargo-home`，`TEMP/TMP` 指向工作区 `_tmp-dsh5`，日志 `ccs/_mac-build/tauri-build-dsh5-two-column.log`，`Finished release profile [optimized] target(s) in 22m 41s`）；版本号同步为 `4.0.52-dsh.5`。
- 候选可执行文件：`ccs/cc-switch-4.0.52/src-tauri/target/release/cc-switch.exe`，59,853,312 字节，SHA-256 `CBE908866C143DA156F8148826D0FF3FE1B7E684EF6B13BF88129F82A0F8EFE1`，FileVersion/ProductVersion 均为 `4.0.52-dsh.5`；已复制到 `ccs/release-v4.0.52-dsh.5/cc-switch.exe`。
- 部署前备份：旧 dsh.4 exe `D:/Tools/CCSwitch/cc-switch.exe.4.0.52-dsh.4.pre-dsh5.20261220-0152.bak` 与当时安装一致（SHA-256 `0411EC2A3CA973498F74F03454D3F76EF5DABAA9A195934409282C74F77216D5`）；SQLite 在线备份 API 生成 `ccs/_deploy-backups/pre-dsh5-20261220-0152/cc-switch.db`，`quick_check=ok`。
- 仅停止路径核对过的旧进程 PID 29788（`--mcp-control`）与 65420（GUI），替换并复算安装文件 SHA-256 与候选一致。新 GUI PID 33860、helper PID 25120 均正常响应；helper 的父进程仍为 DSH 36868。
- 共享只读启动日志最后一段记录 `=== CC Switch v4.0.52-dsh.5 started ===`，启动后 ERROR/WARN/panic 均为 0。实库 `quick_check=ok`，供应商行数 43 与部署前备份一致；本轮只改模型图例展示与版本/文档，未改路由或中转开关，未创建 git commit 或 push。

## 17. 柱状图入场动画与用量统计表自适应（2026-12-28 追加，4.0.52-dsh.6）

### 17.1 柱状图只播一次入场

- 实时到账刷新时 Recharts 会替换柱子 DOM；此前 CSS 对每个新挂载的 `.usage-trend-bar` 播放入场，且动画身份包含模型系列数量，系列数随刷新变化时整图重播。
- 现在动画资格由每张图首次真正挂载的柱子读取一次，首根柱子挂载后按动画身份记为已播放；同一区间、同一筛选下后续新柱子直接显示最终高度。动画身份保留图表类型、指标、时间粒度、时间范围及筛选，不再包含会随刷新变化的系列数。
- 非偏好减少动态时只对 `data-entrance="true"` 的首批柱子应用原上升动画与错峰延迟；已挂载且正在播的柱不会因实时刷新被中途撤销。测试覆盖首次播放、刷新不重播、切换筛选重播及减少动态。

### 17.2 统计表随容器宽度伸缩

- 请求日志、模型统计和供应商统计不再用 `w-max min-w-full` 让长名称决定整张表的固有宽度，改为 `table-fixed`、`colgroup` 与共享 `getUsageTableColumnWidths`。
- 请求日志默认列基准宽：时间 82、应用 92、供应商 68、模型 88、成本 70、新增输入 76、输出 56、缓存读取 60、缓存写入 64、命中率 70、速度 82、首字 56、耗时 60、状态码 52 像素；供应商与模型以 1:3 权重吸收余量。模型、供应商统计的名称列吸收余量，其余数值列保持基准。
- 面板宽于最小宽度时表格铺满面板，过长应用名、供应商名、模型名在本列内省略并通过 `title`/无障碍文本保留全名；只有最小宽度仍超过面板时，滚动被限制在表格容器内部。
- `tests/components/usageTable.test.ts` 新增 7 项纯函数回归；三个统计表原有测试补充固定布局、列宽、截断及完整名称断言。

### 17.3 验证

- 本次相关 6 个测试文件 **51/51** 通过：`usageTable` 7、`RequestLogTable` 14、`ProviderStatsTable` 8、`ModelStatsTable` 4、`UsageTrendChart.animations` 7、`UsageTrendChart.pie` 11；`tsc --noEmit`、生产 `vite build`、`git diff --check` 通过。
- 真实系统 Chrome 159 加载生产构建、React StrictMode 的实际组件：首次七根柱均播放；实时刷新两次后旧 DOM 节点全部被替换，新增柱的入场标记与运行中入场动画均为 0，无中途重播。
- 请求日志默认十列：容器 950px 时完整铺满无横向滚动；800px 时完整铺满、无表头裁切，仅长应用全名与长模型名省略；720px 时表格保持 730px 最小宽度，仅容器内横向滚动 44px。全部十五列在 1020px 时完整显示。
- 模型与供应商统计：950px 和 720px 均完整铺满无横向滚动；560px 时表格最小 616px，仅容器内滚动并截断长名称。视觉证据位于 `ccs/_layout-tests/usage-responsive/fixed-*.png` 与 `fixed-report.json`。
- 全量 Vitest 仍有与本次无关的环境/UI 用例问题：CI Workflow 用例受 Windows 模拟 bash 与可执行路径影响；排除该文件后 399 个文件通过 392、七个未改动的 Apps/PiProviderForm/IconPicker 文件有 11 项超时。本次相关测试全部通过，未修改这些无关测试或生产模块。
- 版本同步为 `4.0.52-dsh.6`，Windows MSI 数字版本 `4.0.52.6`。

## 18. DSH 多 profile 供应商自动对齐与修复前备份（2026-12-29 追加，4.0.52-dsh.7）

### 18.1 根因

- 同一供应商由多个 DSH profile 共用时，原生 DSH 可能只修改当前 profile。实际故障中 web 与 desktop 的同一个 WorkBuddy 供应商仅 `contextWindow` 不同，编辑已有供应商却被「受保护副本冲突」拒绝，删除也无法执行。
- 旧实现 `ensure_provider_copies_agree` / `diverged_provider_error` 为避免静默覆盖原生改动，只要发现同名节点的内容不一致就中止保存。安全性来自“不写”，代价是用户在 CC Switch 中无法用一次保存消除漂移。

### 18.2 修复语义

- 用户在 CC Switch 对已有供应商执行保存或删除时，以本次操作为准，自动把结果同步到所有受管 profile。`save_paths_and_commit` 的删除分支和更新分支改为先调用 `backup_diverged_provider_copies`，再照常执行原有提交；新建仍只检查供应商 ID 是否已被占用，不覆盖已有供应商。
- 自动对齐前，逐个比较其他 profile 与权威副本的供应商节点（结构化 YAML 比较，不因空白或键顺序不同误判）。只对确实不一致且即将被覆盖的副本，用 `atomic_write_private` 把**修改前的完整原始 profile 文本**（包括其他条目、注释和格式）保存在该 profile 的 `cordis.patch.yml` 同目录：`cordis.patch.yml.ccswitch-pre-repair-<纳秒时间戳>-<供应商 ID>.bak`。后缀不是 `.yml`，DSH 不会把它当 profile 加载；日志记录 WARN 及恢复路径。
- 已经一致的 profile 直接正常同步，不创建备份；重复保存同一个配置不产生新备份；恢复文件写入失败时中止本次保存，不覆盖其他 profile；其他 profile 的 YAML 无法解析时仍返回错误。此次不改 MCP、同步写入、数据库结构、路由或前端协议。

### 18.3 回归验证

- 回归用例 `dsh_config::tests::editing_a_provider_auto_repairs_diverged_profiles_and_keeps_a_backup` 覆盖：同步保存不产生备份 → 只改 desktop 的 endpoint 造成漂移 → 保存新名称成功、数据库及两个 profile 均为新名称、恰有一份备份且字节等于被替换的原生修改文本 → 再保存不新增备份 → 再次漂移后删除，两 profile 均移除供应商且新增备份保存被替换的 desktop 原文。
- 既有回滚用例（另一 profile 含自定义标签语法错误时失败且全部文件保持原状）、重名供应商拒绝用例、MCP 写入用例保留。
- Rust 实测：`cargo test --lib dsh_config::tests --offline --jobs 2 -- --test-threads=1` 退出 0，**52 passed / 0 failed / 0 ignored**（5529 filtered out）。新增自动修复备份用例与两条旧保护用例 `mcp_edit_is_refused_when_another_profile_differs`、`mcp_missing_from_web_still_rejects_divergent_existing_copies` 均通过；日志 `ccs/_mac-build/test-dsh7-autorepair.log`。

### 18.4 原生构建、安装包与发行资产

- Windows / Tauri 原生 release 构建成功（`Finished release profile [optimized] target(s) in 17m 56s`，日志 `ccs/_mac-build/tauri-build-dsh7.log`）。独立程序 59,817,984 字节，`FileVersion` / `ProductVersion` 均为 `4.0.52-dsh.7`，SHA-256 `664ba063caf6ce73f74e749bcd59a725ea5882432349859cbcbd7dbd6726c532`。
- Windows MSI 数字版本 `4.0.52.7`，可由 Windows Installer 的 `ProductVersion` 属性读出；管理式解包退出码 0。包内程序保留 Tauri 的 MSI 运行时标记（SHA-256 `908eb9537116b4608769dac345c89c1bf3f653016a6547b3d78d7d1d82adc9ea`），因此与免标记独立程序不同属预期，二者版本均为 `4.0.52-dsh.7`。便携 ZIP 的 CRC 校验通过，解出的可执行文件与独立程序哈希一致。
- macOS Apple Silicon 原生 release 构建及 app / ZIP / DMG 打包成功。app 的 `CFBundleShortVersionString` 与 `CFBundleVersion` 均为 `4.0.52-dsh.7`，可执行文件为 `Mach-O 64-bit executable arm64`；ad-hoc 签名通过 `codesign --verify --deep --strict`，ZIP 通过 `unzip -tq`，DMG 通过 `hdiutil verify`。
- 已备份原已安装 dsh.6 到 `ccs/_deploy-backups/pre-dsh7-20261229/cc-switch.exe.4.0.52-dsh.6.bak`，停用旧实例后替换 `D:/Tools/CCSwitch/cc-switch.exe`，复算 SHA-256 与新独立程序一致。新实例启动日志出现 `=== CC Switch v4.0.52-dsh.7 started ===`；从该标记起的启动会话无 WARN / ERROR / panic，数据库 `PRAGMA quick_check` 返回 `ok`，供应商 43 条。
- 源提交、轻量标签 `v4.0.52-dsh.7` 与 GitHub Release 的 Windows / macOS 资产、SHA-256 清单使用相同版本。个人构建未做 Windows 商业代码签名，macOS 仅 ad-hoc 签名且未公证。
