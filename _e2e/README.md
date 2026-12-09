# CC Switch 后台 UI 自动化（无物理鼠标）

这是一套给 CC Switch（Tauri v2 + WebView2）用的真实界面截图 / DOM 操作通道。

## 硬约束

- **不移动系统鼠标、不注入系统键盘事件、不抓屏。**
- 点击和输入走 **WebView2 CDP** 的 Runtime.evaluate / Input.insertText / Input.dispatchKeyEvent。
- 截图走 **CDP Page.captureScreenshot**（后台渲染进程 API），不是 PrintWindow/GDI 屏幕抓取。
- 脚本中没有 SetCursorPos、mouse_event、keybd_event、SendKeys、PowerShell SendKeys、自动化鼠标库。
- Win32 窗口消息 + PrintWindow 仅作为本文档记录的后备方案，当前脚本不需要也不使用。

## 环境

- Windows + 已安装 WebView2 Runtime
- Node.js >= 22（当前验证版本 v24.21.0，Node 自带全局 WebSocket，不装 ws）
- CC Switch 已构建：src-tauri/target/release/cc-switch.exe 或 D:\Tools\CCSwitch\cc-switch.exe

## 启动

在仓库根目录执行：

~~~powershell
node _e2e/start-app.mjs
~~~

脚本会：

1. 查找 D:\Tools\CCSwitch\cc-switch.exe，再找仓库 release 产物；
2. 检查 exe 是否比 src/**、src-tauri/src/** 和构建配置旧；缺失/过期时调用仓库上一级 ccswitch-build.ps1 -Mode build；
3. 以仅回环可用的调试参数启动：
   WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222 --remote-allow-origins=*
4. 等待 9222 就绪，打印 pid 和 /json/list target 列表，并写入 _e2e/app.pid.json、_e2e/app-launch.log。

如果已有 9222，脚本会复用现有实例，不会重复启动。
不想自动构建可加 --no-build；指定 exe 可设环境变量 CCSWITCH_EXE。

## 操作

所有命令都默认选择第一个 page target；多 target 时用 --target-id。

~~~powershell
# 查看 target
node _e2e/cdp.mjs list

# 后台截图，默认等 1000ms
node _e2e/cdp.mjs shot --out _e2e/shots/01-main.png --wait 1200

# 读 DOM / 页面状态
node _e2e/cdp.mjs eval --js "document.body.innerText.slice(0, 2000)"

# 按可见文字点击（优先 button/a/role=button/tab/menuitem，选文字最短、子节点最少的）
node _e2e/cdp.mjs click --text "Trae CN"

# 聚焦 CSS 选择器后用 CDP Input.insertText 输入
node _e2e/cdp.mjs type --selector "input[name=name]" --value "我的供应商"

# 等待元素
node _e2e/cdp.mjs wait --selector "[role=dialog]" --timeout 10000

# 发送按键（Enter/Escape/Tab/Backspace/ArrowUp/ArrowDown）
node _e2e/cdp.mjs key --key Escape
~~~

click 调用页面的 .click()，不会发出 OS 级输入；React 的合成事件会正常触发。
type 先用 DOM .focus() 聚焦，再用 CDP Input.insertText 插入文字；不会使用剪贴板或键盘模拟器。

## 截图产物

统一放 _e2e/shots/，命名如：

- 01-main.png：主界面
- 02-trae-cn.png：Trae CN 页面
- 03-dsh.png：DSH 页面
- 04-usage.png：用量统计页（含日志表格）
- 05-settings.png：设置页

截图后必须用 read_image 真正看图，确认不是黑图/白图/空窗。

## 停止

~~~powershell
node _e2e/stop-app.mjs
~~~

只 kill _e2e/app.pid.json 里记录的进程树，不碰其他 msedgewebview2.exe。

## 已知限制

- WebView2 的 --remote-debugging-port 是 Chromium 调试端口，仅绑定 127.0.0.1；不要把端口暴露到公网。
- 若系统策略禁用了 WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS，或 WebView2 Runtime 版本过旧，9222 不会出现；此时可退到 Win32 PostMessage + PrintWindow 后台截图，但那仍不允许物理鼠标。
- 页面若在原生窗口层弹系统对话框（非 DOM），CDP 无法操作；本套脚本只处理 WebView2 内的 DOM UI。
- CDP target 可能包含 devtools 等非页面对象，脚本只选择 page/webview。
