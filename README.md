<div align="center">
  <img src="assets/logo.png" width="88" alt="TwopDock Logo" />
  <h1>TwopDock</h1>
  <p>一个轻量级的 Windows 设备电量监控工具，在任务栏实时显示无线鼠标、耳机、手柄、键盘等设备的电量状态。</p>
</div>

## 界面演示

![TwopDock 演示](assets/demo.gif)

## 主要功能

- **任务栏电量 Dock**：常驻任务栏左下角展示设备电量，支持指定显示屏幕（主屏或副屏），悬停可查看设备名称与详细电量；自动适配深浅色主题、系统主题色（关闭时使用 Logo 皇家蓝）及默认/小任务栏尺寸；按屏幕独立检测全屏游戏或观影并自动避让。
- **多样式电量条**：支持横向与竖向两种电量条样式，在设置页中可通过可视化预览直接切换；支持同品类设备合并显示。
- **设备列表与快捷设置**：点击 Dock 栏或系统托盘即可展开设备列表，查看在线设备、连接方式与充电状态，并支持展开/收起离线设备；设置页支持调整检测频率、显示屏幕、电量条样式、使用系统主题色、同品类设备合并与开机自启。
- **低电量提醒**：支持开关与提醒阈值设置（10% / 15% / 20% / 30%）；在线且未充电的设备低于阈值时通过 Windows 系统通知提醒一次，开始充电或电量回升后自动重新武装。
- **任务栏隐藏兼容**：当系统隐藏任务栏时，自动隐藏 Dock 栏并在设置页禁用 Dock 相关选项，仍可通过系统托盘随时查看设备列表；重新开启任务栏后自动恢复。
- **多品牌设备支持**：支持雷蛇（Razer）、罗技（Logitech）、HyperX、Compx 无线外设、Xbox / DualSense / DualShock 手柄、标准 HID 电量设备及系统蓝牙电量设备，设备插拔或唤醒后自动更新电量。

## 下载与使用

前往 [Releases](https://github.com/ruirui314/TwopDock/releases) 页面下载最新版本：

- **安装版（推荐）**：运行 `TwopDock-Setup-x64.exe`，安装时自动创建开始菜单快捷方式（支持 `Win+Q` 搜索）、可选桌面快捷方式与开机自启，升级/卸载时自动平滑退出运行中的实例，并支持在系统「应用和功能」中卸载。
- **绿色便携版**：下载 `TwopDock.exe` 或 `TwopDock-windows-x64.zip`，解压后直接运行即可。

## 自行编译与打包

1. 安装 Rust（MSVC 工具链）后，在项目根目录执行：

   ```powershell
   cargo test
   cargo build --release
   ```

   产物位于 `target/release/TwopDock.exe`。

2. 如需打包 Windows 安装程序，安装 Inno Setup 6 后执行：

   ```powershell
   ISCC.exe installer\TwopDock.iss
   ```

   产物位于 `dist/TwopDock-Setup-x64.exe`。

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
