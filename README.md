<div align="center">
  <img src="assets/logo.png" width="88" alt="TwopDock Logo" />
  <h1>TwopDock</h1>
  <p>一个轻量级的 Windows 外设电量监控工具，基于 <strong>Rust + Win32 / Direct2D</strong> 开发，在任务栏区域实时显示无线鼠标、耳机、手柄、键盘等外设的电量状态。</p>
</div>

## 界面演示

![TwopDock 演示](assets/demo.gif)

## 功能特性

- **任务栏悬浮 Dock**：贴合 Windows 任务栏左下角展示外设电量，悬停槽位显示设备名与电量提示，自适应系统深浅色主题、Windows 系统主题色与高 DPI 缩放；全屏游戏或视频时自动取消置顶让出画面。
- **多品牌 / 多协议支持**：
  - **Razer（雷蛇）** 无线外设
  - **Logitech（罗技）** 无线外设
  - **HyperX** 无线外设
  - **游戏手柄**（Xbox / XInput 及常见 HID 手柄）
  - **系统 PnP 电池设备**（Windows 原生暴露电池信息的蓝牙等设备）
- **Win11 原生 Acrylic 飞出面板**：
  - 点击任务栏 Dock 展开 **设备列表**，查看全部在线外设、连接协议与充电状态；离线/休眠设备默认折叠，可一键展开或收起。
  - 点击面板右上角齿轮图标切换 **设置页**，支持调整电量检测频率（15s / 30s / 1m / 2m / 5m）、切换「电量充足使用系统主题色」（默认开启，关闭时显示绿色）、切换「同品类合并细线」以及开机自启。
- **事件驱动刷新 + 系统托盘常驻**：监听 Windows 设备插拔事件即时刷新状态；系统托盘悬浮显示 `TwopDock`，右键提供简洁的「设备列表 / 退出应用」菜单。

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
- `use_system_accent`：电量充足（`> 30%`）时是否使用 Windows 系统主题色，默认 `true`
- `merge_same_category`：是否合并同品类设备并在底部以细线堆叠显示，默认 `true`
- `hide_sleeping`：是否隐藏休眠/未开机设备，默认 `false`

运行日志位于 `%TEMP%\battery_dock.log`，排查问题时可查看该文件。

## Roadmap

- [x] 补充界面演示 GIF 与品牌 Logo
- [x] 自动构建 GitHub Release 流程
- [ ] 持续适配更多品牌与型号的无线外设
- [ ] 优化多显示器与不同任务栏布局下的适配细节
- [ ] 低电量系统通知提醒

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
