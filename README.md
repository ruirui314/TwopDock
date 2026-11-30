# TwopDock

一个轻量级的 Windows 外设电量监控工具，基于 **Rust + Win32 / Direct2D** 开发，用于在任务栏区域实时显示无线鼠标、耳机、手柄、键盘等外设的电量状态。

## 功能特性

- **任务栏悬浮 Dock**：贴合 Windows 任务栏展示外设电量，自适应系统深浅色主题与高 DPI 缩放。
- **多品牌 / 多协议支持**：
  - **Razer（雷蛇）** 无线外设
  - **Logitech（罗技）** 无线外设
  - **HyperX** 无线外设
  - **游戏手柄**（Xbox / XInput 及常见 HID 手柄）
  - **系统 PnP 电池设备**（Windows 原生暴露电池信息的蓝牙等设备）
- **智能显示与交互**：
  - **同品类合并**：支持将同类型设备合并槽位，通过底部细线直观展示多个设备电量。
  - **休眠状态处理**：可选择隐藏休眠/未开机设备，或保留上次已知电量并以半透明置灰显示。
  - **飞出面板（Flyout）**：支持展开查看全部设备详情与连接方式，以及快速调整设置。
  - **系统托盘常驻**：支持一键手动刷新、配置检测间隔（15s / 30s / 60s / 120s / 300s）与开机自启。

## 环境要求与编译

- **运行环境**：Windows 10 / Windows 11
- **编译环境**：[Rust](https://www.rust-lang.org/)（Edition 2021）

```powershell
# 克隆仓库
git clone https://github.com/ruirui314/TwopDock.git
cd TwopDock

# 编译 Release 版本
cargo build --release
```

编译完成后，可执行文件位于：

```text
target/release/battery_dock.exe
```

## 使用与配置

1. 直接运行 `battery_dock.exe` 即可启动，程序会在系统托盘常驻并在任务栏显示电量 Dock。
2. 配置文件自动保存于：

```text
%APPDATA%\BatteryDock\config.json
```

常用配置项：
- `poll_interval_secs`：电量轮询间隔（秒），默认 `60`
- `merge_same_category`：是否合并同品类设备显示，默认 `true`
- `hide_sleeping`：是否隐藏休眠/未开机设备，默认 `false`

运行日志位于 `%TEMP%\battery_dock.log`，排查问题时可查看该文件。

## Roadmap

- [ ] 完善功能后补充界面预览截图 / GIF 演示
- [ ] 持续适配更多品牌与型号的无线外设
- [ ] 优化多显示器与不同任务栏布局下的适配细节
- [ ] 低电量提醒与自动构建 Release 流程

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
