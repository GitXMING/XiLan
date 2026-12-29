# 息澜（XiLan）

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)

面向 **Windows 11**（兼容 **Windows 10 20H2+**）的极致轻量、零冗余、**液态玻璃质感灵动岛**桌面监控工具。

息澜将 **TrafficMonitor** 的核心系统监控能力与 **Mem Reduct 3.5.1** 级别的一键深度内存清理合二为一，以现代化的顶部液态玻璃胶囊与侧边微光条隐藏交互替代传统悬浮窗，同时保持极低的资源开销。

> **项目状态**：v1.0 **M0–M5** 核心功能已完成实现，并已通过本地 Release 构建、格式检查与自动化单元/桌面自测；管理员权限下的真实内存释放量、Windows 任务计划程序登录自启及拔电开机等系统级场景待真机高权限运行最终确认。

---

## 核心特性（v1.0）

### 1. 实时硬件与网络监控（1Hz 低开销采样）

| 监控项 | 精简态（胶囊） | 展开态 / 侧边滑出态 | 采集说明 |
| --- | --- | --- | --- |
| **CPU 占用** | `CPU 18%` | 百分比 + 迷你进度条 | 基于 `GetSystemTimes` 差分计算全局利用率 |
| **内存占用** | `MEM 68%` | 百分比 + 进度条 + `已用 / 总量 GB` | 基于 `GlobalMemoryStatusEx`，清理内存后即时刷新 |
| **GPU 占用** | `GPU 34%` | 最高负载物理显卡占比 + 进度条 + 双卡明细 | 结合 DXGI 枚举与 PDH `GPU Engine`（与任务管理器同源），自动过滤软件及虚拟显示适配器（如 `OrayIddDriver`、GameViewer），兼容核显 + 独显混合笔记本 |
| **实时网速** | `↓2.4M ↑180K` | `↓ X.X MB/s` / `↑ XXX KB/s` | 基于 `GetIfTable2` 过滤回环、未连接及虚拟隧道网卡，汇总活跃物理网卡总速率，自动切换 `B/s` / `KB/s` / `MB/s` |

所有动态数值采用等宽数字（Tabular Figures / Monospace）与固定最小槽宽排版，避免位数变化引起胶囊抖动。

### 2. 一键深度内存清理（手动触发）

- **三处便捷入口**：顶部展开态「一键清理内存」、侧边滑出态「清理」、系统托盘右键菜单「一键清理内存」。
- **原生全量清理（管理员权限）**：后台线程调用 `ntdll.dll!NtSetSystemInformation`，依次清理进程工作集（Working Sets）、系统文件缓存（System File Cache）、修改页列表（Modified Page List）、备用页列表（Standby List & Low Priority Standby List），并触发物理内存页合并（Combine Memory Lists）。
- **流畅反馈**：清理过程异步执行不阻塞 UI，完成后展示实际释放量（如 `✓ 已释放 X.X GB 内存` 或 `MB`）约 `1.9s` 后平滑回弹。

### 3. 液态玻璃视觉与灵动岛交互

- **真实毛玻璃材质与主题自适应**：基于 `Windows.UI.Composition` 实现实时背景高斯模糊、动态无锯齿圆角裁剪、顶部镜面高光与折射描边；监听 `WM_SETTINGCHANGE` 在 1 秒内自动跟随 Windows 深色 / 浅色模式。
- **顶部灵动岛**：默认位于主显示器水平居中、距顶 `8px`；鼠标悬停停留 `≥ 180ms` 以二阶阻尼弹簧动画展开详情，移出 `≥ 260ms` 自动收回；胶囊外透明画布区域 100% 鼠标穿透。
- **拖拽吸附与侧边微光条隐藏**：拖拽至屏幕左/右边缘 `< 48px` 或点击「贴左」「贴右」即可缩进屏幕边缘，仅露出 `6~8px × 64px` 液态玻璃微光细条（支持沿侧边上下拖动并记忆高度）；鼠标贴边自动滑出竖排监控与快捷操作面板，移出 `≥ 320ms` 自动缩回。
- **全屏自动避让**：每 `500ms` 检测全屏游戏或全屏视频并自动隐藏（排除桌面与任务栏），退出全屏后恢复隐藏前形态。
- **按需渲染省电**：动画静止后立即停止高频帧循环，平时仅在 1Hz 指标更新时重绘 1 帧。

### 4. 系统集成与配置持久化

- **单实例与极简托盘**：命名 Mutex 单实例保护；全部常用操作（清理内存、顶部/左侧/右侧停靠切换、全屏自动隐藏、开机静默自启、退出）收敛在极简托盘右键菜单。
- **无 UAC 弹窗开机自启**：通过 Windows 任务计划程序注册 `XiLanMonitor` 登录任务（`HIGHEST` 权限，并关闭交流电源限制以兼容笔记本电池开机）。
- **纯文本配置**：停靠模式、所在显示器、侧边垂直高度及全屏避让开关默认自动保存至 `%APPDATA%\XiLan\config.toml`；当可执行文件同目录已存在 `config.toml`（或 `APPDATA` 不可用）时优先启用同目录便携模式。

---

## 克制原则（Non-Goals）

为保持产品纯粹与极低开销，息澜明确**不做**以下功能：

- 不做音乐播放控制、歌词展示或音频频谱。
- 不做通知转发、剪贴板历史、文件暂存架、便签、天气、番茄钟、AI 额度监控。
- 不做插件市场、皮肤主题商店或任务栏强行嵌入。
- 不做定时自动清理或阈值自动清理内存（仅保留手动一键清理）。
- 不做硬件温度 / 风扇转速采集（不引入 WinRing0 等内核驱动）。
- 不做复杂设置弹窗窗口。

---

## 设计性能目标

| 维度 | v1.0 验收指标 |
| --- | --- |
| **产物形态** | Release 单文件绿色 `.exe`，无外部 DLL / Runtime 依赖，目标体积 `≤ 5 MB` |
| **内存占用** | 常驻稳定后私有工作集目标 `8~18 MB`（硬上限 `< 25 MB`） |
| **CPU 占用** | 静止监控状态下平均 `< 0.5%` |
| **平台与显示** | Windows 11（兼容 Windows 10 20H2+），完整支持多显示器与高 DPI（100%–200%） |

---

## 技术栈与项目结构

### 技术栈

- **开发语言**：Rust（Edition 2024；推荐 `x86_64-pc-windows-gnullvm` + LLVM-MinGW UCRT，亦兼容 `x86_64-pc-windows-msvc`）
- **系统绑定**：Microsoft 官方 `windows` crate（Win32 / WinRT 按需启用 features）
- **渲染管线**：Direct3D 11（前景优先 WARP、硬件回退以控制私有工作集）+ Direct2D 1.1 + DirectWrite + `Windows.UI.Composition`（DWM 硬件合成 `HostBackdropBrush` 实时背景模糊）
- **底层接口**：`GetSystemTimes`、`GlobalMemoryStatusEx`、`GetIfTable2`、DXGI / D3DKMT、PDH、`ntdll.dll!NtSetSystemInformation`、Task Scheduler 2.0 COM
- **配置与构建**：零膨胀手写 TOML 键值读写、`build.rs` 嵌入 `PerMonitorV2` + `requireAdministrator` Manifest 及托盘图标

### 项目目录结构

```text
XiLan/
├── Cargo.toml
├── build.rs                      # 嵌入 app.manifest 与托盘图标资源
├── assets/
│   ├── app.manifest              # PerMonitorV2 + requireAdministrator
│   ├── app.rc                    # Win32 资源脚本
│   └── app.ico                   # 应用与托盘图标
└── src/
    ├── main.rs                   # Windows GUI 入口与启动错误提示
    ├── lib.rs                    # 单实例互斥锁、WinRT 初始化、--debug-metrics 诊断入口
    ├── config.rs                 # 默认 %APPDATA%\XiLan\config.toml（支持同目录便携模式优先）
    ├── state.rs                  # 全局交互状态机（停靠、展开、清理反馈、主题）
    ├── monitor/
    │   ├── mod.rs                # 1Hz 后台采样线程与线程安全快照
    │   ├── cpu.rs                # GetSystemTimes 差分 CPU 利用率
    │   ├── memory.rs             # GlobalMemoryStatusEx 物理内存监控
    │   ├── network.rs            # GetIfTable2 物理网卡网速聚合
    │   └── gpu.rs                # DXGI/D3DKMT 物理 GPU 过滤 + PDH 利用率采集
    ├── cleaner/
    │   └── mod.rs                # NtSetSystemInformation 原生内存清理
    ├── render/
    │   ├── mod.rs                # 按需渲染管线与静止停帧控制
    │   ├── composition.rs        # WinRT Compositor 实时背景模糊与动态圆角裁剪
    │   ├── d2d.rs                # D3D11 / Direct2D 1.1 / DirectWrite 前景绘制
    │   ├── spring.rs             # 二阶阻尼弹簧物理插值引擎
    │   └── theme.rs              # Windows 深浅色主题读取与液态玻璃调色板
    └── platform/
        ├── mod.rs
        ├── window.rs             # 无边框置顶透明窗口、DPI、拖拽磁吸与鼠标穿透
        ├── fullscreen.rs         # 前台全屏游戏/视频检测与自动避让
        ├── tray.rs               # Shell_NotifyIconW 托盘图标与极简右键菜单
        └── autostart.rs          # Windows 任务计划程序静默管理员自启
```

---

## 本地构建说明

### 1. 准备轻量编译环境（PowerShell）

无需安装完整 Visual Studio，推荐使用 `Rustup` + `LLVM-MinGW (UCRT)`：

```powershell
winget install -e --id MartinStorsjo.LLVM-MinGW.UCRT --accept-source-agreements --accept-package-agreements
winget install -e --id Rustlang.Rustup --accept-source-agreements --accept-package-agreements
# 重开终端或刷新 PATH 后：
rustup default stable-x86_64-pc-windows-gnullvm
```

> 若本地已安装 MSVC Build Tools，也可直接使用 `x86_64-pc-windows-msvc` 工具链构建。

### 2. 编译 Release 产物与运行测试

```powershell
cargo build --release
cargo test --release --lib
```

构建完成后将在 `target/release/xilan.exe` 生成单文件绿色可执行程序（约 534 KB，无外部 MinGW 运行库依赖）。运行程序时将通过嵌入式 Manifest 请求管理员权限，以启用完整的底层内存清理能力。

---

## 开发路线图

| 里程碑 | 目标内容 | 当前状态 |
| --- | --- | --- |
| **M0** | 项目脚手架、`PerMonitorV2` + `requireAdministrator` Manifest 嵌入、单实例与配置持久化 | 已完成实现与本地验证 |
| **M1** | 系统监控采集模块（CPU / 内存 / 双显卡 GPU 过滤采集 / 物理网速聚合） | 已完成实现与本地验证 |
| **M2** | 原生内存清理模块（`NtSetSystemInformation` 全量清理与释放量反馈） | 已完成实现与本地验证（管理员实机释放量待真机确认） |
| **M3** | 液态玻璃渲染管线与二阶阻尼弹簧引擎（实时背景模糊、主题跟随、鼠标穿透） | 已完成实现与本地验证 |
| **M4** | 完整交互闭环（悬停展开、清理动效、拖拽侧边隐藏、全屏避让、多屏高 DPI） | 已完成实现与本地验证（多屏/全屏实物待真机确认） |
| **M5** | 极简系统托盘、任务计划程序静默自启、DXGI 设备丢失恢复与最终性能打磨 | 已完成实现与本地验证（登录/拔电自启待真机确认） |

---

## 开源协议

本项目基于 [MIT License](./LICENSE) 开源，详情请查阅仓库根目录下的 [LICENSE](./LICENSE) 文件。
