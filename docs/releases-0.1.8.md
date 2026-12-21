# wterm v0.1.8

日期：2026-12-21。本次版本修复自定义标题栏最大化/还原按钮图标不随窗口状态变化的问题，并发布 Windows x64 新安装包。

## 更新

- 标题栏 `#window-maximize` 按钮改为根据 `isMaximized()` 和 `isFullscreen()` 动态切换最大化（单方框）与还原（双层叠方框）图标，并同步 `title`、`aria-label` 与 `data-window-state`。
- 在应用启动、按钮点击、标题栏双击以及窗口尺寸变化（`onResized`，覆盖快捷键、拖拽贴边和拖拽还原）时自动同步状态，并使用请求序号防止并发乱序覆盖。
- 新增 UI 回归测试覆盖按钮点击、双击标题栏空白区及全屏/还原 resize 事件下的图标切换。
- 应用、锁文件、设置页、官网和 Explorer 扩展版本统一为 `0.1.8`。
- 包含自 `v0.1.5` Release 以来的全部改动（含 `0.1.6` AI 助手与本机会话历史、`0.1.7` Windows Ctrl 点击目录不卡死修复）。

## 安装与兼容范围

- Windows x64 安装包：推荐 `wterm_0.1.8_x64-setup.exe`（NSIS），同时提供 `wterm_0.1.8_x64_en-US.msi` 与 `SHA256SUMS.txt`。退出已有 wterm 后安装并重新打开；原有配置和历史继续使用既有应用数据目录。
- 安装程序与 Explorer 身份包未签名。Explorer 注册及 Windows 11 菜单交互继续遵循 [资源管理器集成](windows-explorer.md) 的要求。
