# TwopDock 项目与开发上下文（Local Handoff）

> 本文档整理自云端会话（2026-12-01）与仓库当前状态，便于切换到**本地模式**后快速恢复开发上下文。
>
> **说明**：云端不同对话窗口之间相互隔离，当前云端虚拟机仅包含本次对话与仓库代码本身；如你在其他独立云端对话中做过未写入仓库的口头约定，建议在本机补充到本文档或直接贴给本地 AI 助手。

---

## 1. 项目概览

- **仓库**：`ruirui314/TwopDock`（产物名：`battery_dock.exe`）
- **定位**：轻量级 Windows 10/11 任务栏外设电量监控工具，实时显示无线鼠标、耳机、手柄、键盘等设备电量。
- **技术栈**：Rust（Edition 2021）+ `windows` crate `0.58`（Win32 API / Direct2D / DirectWrite / SetupAPI / HID / XInput）+ `serde` / `serde_json`
- **当前分支状态**：基于 `main`（最新提交 `20e8460`，已存在 tag `v0.1.0`）

### 最近提交记录
- `20e8460` `ci: auto-increment patch version and publish release on main push`
- `d2c0570` `ci: add GitHub Actions workflows for CI build and Release`
- `c555d11` `Add README.md`
- `200dbfe` `Initial commit`

---

## 2. 代码结构

```text
TwopDock/
├── Cargo.toml                  # crate 名为 battery_dock，release 开启 opt-level="s", lto=true, strip=true
├── README.md                   # 项目说明、配置与 Roadmap
├── .github/workflows/
│   ├── ci.yml                  # PR 到 main 时在 windows-latest 执行 cargo build --release
│   └── release.yml             # push 到 main / v* tag 时自动递增 patch 版本并发布 GitHub Release
└── src/
    ├── main.rs                 # 程序入口、托盘图标、消息循环与后台电量轮询调度
    ├── config.rs               # AppConfig、DeviceBattery、DeviceCategory、配置持久化与开机自启注册表
    ├── hid/
    │   ├── mod.rs              # HID 设备枚举（SetupDi* / HidD_*）与通用 HID I/O 封装
    │   ├── razer.rs            # Razer 无线外设电量协议
    │   ├── logitech.rs         # Logitech（HID++）无线外设电量协议
    │   ├── hyperx.rs           # HyperX 无线外设电量协议
    │   ├── gamepad.rs          # Xbox / XInput 与常见 HID 手柄电量
    │   └── pnp_battery.rs      # Windows 原生 PnP 电池设备（如蓝牙外设）
    └── ui/
        ├── mod.rs              # UI 模块导出
        ├── d2d.rs              # Direct2D / DirectWrite 渲染封装
        ├── dock.rs             # 任务栏悬浮 Dock 窗口、图标/电量条绘制、同品类合并与休眠置灰显示
        └── flyout.rs           # 点击展开的飞出详情面板与快捷设置交互
```

---

## 3. 核心配置与运行时路径

- **配置文件**：`%APPDATA%\BatteryDock\config.json`（由 `src/config.rs` 中的 `AppConfig` 管理）
  - `poll_interval_secs`：轮询间隔（秒），支持 `15 / 30 / 60 / 120 / 300`，默认 `60`
  - `merge_same_category`：同品类设备合并显示（底部细线堆叠），默认 `true`
  - `hide_sleeping`：是否隐藏休眠/未开机设备（`false` 时半透明置灰显示），默认 `false`
- **开机自启**：写入注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`（键名 `BatteryDock`）
- **运行日志**：`%TEMP%\battery_dock.log`

---

## 4. 构建与 CI/CD 注意事项

1. **必须在本机 Windows 环境编译运行**：
   - 项目强依赖 Win32 / Direct2D / HID / XInput，无法在 Linux 云端容器内完成本地运行与硬件外设联调（这也是切换到本地模式的核心原因）。
   - 本机编译命令：
     ```powershell
     cargo build --release
     # 产物路径: target\release\battery_dock.exe
     ```
2. **Release 自动触发规则（`.github/workflows/release.yml`）**：
   - 任何直接推送到 `main` 的提交都会触发 `Auto Release`，自动读取最新 `v*` tag 并递增 patch 版本号、构建 `TwopDock-windows-x64.zip` 并发布 GitHub Release。
   - **建议**：日常开发建议先在功能分支开发并提 PR（触发 `ci.yml` 编译检查），确认需要发版时再合并到 `main`。

---

## 5. 待办 / Roadmap（源自 `README.md`）

- [ ] 完善功能后补充界面预览截图 / GIF 演示
- [ ] 持续适配更多品牌与型号的无线外设
- [ ] 优化多显示器与不同任务栏布局下的适配细节
- [ ] 低电量提醒
- [ ] （后续可扩展）将具体外设调试抓包、PID/VID 清单与测试记录直接沉淀到仓库文档中
