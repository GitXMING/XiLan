<div align="center">

<img src="./docs/images/icon.png" width="88" alt="XiLan Logo" />

# 息澜（XiLan）

**面向 Windows 11 / 10 的极致轻量、零冗余、液态玻璃质感灵动岛桌面监控工具**

简体中文 | [English](./README_EN.md)

[![Platform](https://img.shields.io/badge/Windows-11%20%7C%2010%2020H2%2B-0078D6?logo=windows)](https://github.com/GitXMING/XiLan/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-Edition%202024-DEA584?logo=rust)](https://www.rust-lang.org/)
[![Release](https://img.shields.io/badge/Release-v1.0.3-2EA44F)](https://github.com/GitXMING/XiLan/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)

</div>

息澜（XiLan）将实时系统硬件与网络监控、以及一键深度物理内存清理融于一枚现代液态玻璃灵动岛胶囊之中，支持顶部自由拖拽停靠与侧边竖向摘要 / 展开详情 / 浮动气泡三形态切换，以纯 Rust 原生 Win32 / WinRT 实现，单文件绿色便携、零外部依赖且资源占用极低。

---

## 界面预览

### 顶部精简态（深色 / 浅色）

| 深色模式（Dark） | 浅色模式（Light） |
| :---: | :---: |
| <img src="./docs/images/dark-compact.png" width="420" alt="顶部精简态 - 深色" /> | <img src="./docs/images/light-compact.png" width="420" alt="顶部精简态 - 浅色" /> |

### 顶部展开态（深色 / 浅色）

| 深色模式（Dark） | 浅色模式（Light） |
| :---: | :---: |
| <img src="./docs/images/dark-expanded.png" width="420" alt="顶部展开态 - 深色" /> | <img src="./docs/images/light-expanded.png" width="420" alt="顶部展开态 - 浅色" /> |

### 侧边停靠形态（竖向摘要 / 展开详情 / 浮动气泡）

| 左侧竖向摘要（深色） | 右侧竖向摘要（浅色） | 侧边展开详情（深色） | 手动收起气泡（深色） |
| :---: | :---: | :---: | :---: |
| <img src="./docs/images/dark-side-summary.png" width="110" alt="左侧竖向摘要 - 深色" /> | <img src="./docs/images/light-side-summary.png" width="110" alt="右侧竖向摘要 - 浅色" /> | <img src="./docs/images/dark-side-detail.png" width="206" alt="侧边展开详情 - 深色" /> | <img src="./docs/images/dark-bubble.png" width="78" alt="手动收起浮动气泡 - 深色" /> |

---

## 核心特性

### 1. 实时硬件与网络监控（1Hz 低开销采样）

| 监控项 | 精简态 / 侧边摘要 | 展开详情态 | 采集说明 |
| --- | --- | --- | --- |
| **CPU 占用** | `CPU 18%` | 百分比 + 进度条 | 基于 `GetSystemTimes` 差分计算全局利用率 |
| **内存占用** | `MEM 68%` | 百分比 + 进度条 + `已用 / 总量 GB` | 基于 `GlobalMemoryStatusEx`，执行内存清理后即时刷新 |
| **GPU 占用** | `GPU 34%` | 主物理显卡占比 + 进度条 + 双物理显卡明细 | DXGI 物理适配器过滤（自动剔除软件/虚拟显示驱动）+ **PerfLib v2** 原生性能计数器（含 PDH 回退），原生兼容核显 + 独显混合设备 |
| **实时网速** | `↓2.4M ↑180K` | `↓ X.X MB/s` / `↑ XXX KB/s` | 基于 `GetIfTable2` 过滤回环、未连接及虚拟隧道接口，聚合活跃物理网卡总速率，自动切换 `B/s` / `KB/s` / `MB/s` |

所有动态数字均采用等宽数字（Tabular Figures / Monospace）与固定槽宽排版，避免位数变化引起的视觉抖动。

### 2. 一键深度内存清理

- **统一入口**：展开面板中的单色矢量图标清理按钮 + 系统托盘右键菜单「一键清理内存」。
- **原生六项深度清理**：在后台异步线程调用 `ntdll.dll!NtSetSystemInformation`，依次执行进程工作集清理（Working Sets）、系统文件缓存清理（System File Cache）、修改页列表刷新（Modified Page List）、备用页列表清理（Standby List）、低优先级备用页清理（Low Priority Standby List）以及物理内存页合并（Combine Memory Lists）。
- **无阻塞轻量后台交互**：从面板点击即刻响应并立即收起回监控条 / 侧边摘要，不再锁定全屏弹窗或阻塞悬停、拖拽与形态切换（托盘菜单触发则保持当前形态不变）；清理执行期间在 `MEM` 区域与浮动气泡上以轻量时钟图标提示状态，完成后原位短暂反馈实际释放量（或异常提示）并即时刷新内存读数。

### 3. 液态玻璃质感与灵动岛 / 侧边自由交互

- **真实液态玻璃材质**：基于 `Windows.UI.Composition` 实时背景高斯模糊（`HostBackdropBrush`）叠加 Direct2D 双层内缘折射高光描边与柔和阴影，兼顾高通透感与文字可读性。
- **系统主题与透明度自适应**：监听 Windows 设置变化，自动跟随 `SystemUsesLightTheme`（深浅色切换）与 `EnableTransparency`（开启/关闭透明效果回退）。
- **顶部自由横向拖拽**：按住顶部胶囊的非按钮区域即可自由左右拖动并持久化记忆水平位置（`top_x_ratio`），悬停自动展开详情面板。
- **侧边停靠三形态**：将窗口拖至屏幕左/右边缘 `< 48 DIP` 或点击左右停靠图标按钮即可自动贴边；侧边默认展示**竖向摘要**（包含 CPU / 内存 / GPU 占比与实时上下行网速），点击即可展开**完整详情面板**，点击底部减号按钮可**手动收起为浮动气泡**，点击气泡随时恢复。
- **侧边拖动与回弹**　按住侧栏或气泡的非按钮区域，移动达到 `4 DIP` 即可拖动。向屏幕中央拉时，玻璃轮廓会逐渐露出圆角并跟随指针。松手后面板回弹贴边，途中可以再次抓住。沿边上下拖动可调整并保存高度，按 `Esc` 可取消。
- **无干扰桌面体验与主动资源回收**：胶囊外透明区域 **100% 鼠标穿透**；每 **500ms** 自动检测全屏游戏或视频并避让隐藏；采用按需渲染管线，动画静止后立即停帧，并在侧边回弹、顶部回缩、侧边详情收起或气泡切换结束后主动回收闲置 Direct2D / DXGI 图形缓存。

### 4. 系统集成与配置持久化

- **单实例保护**：命名 Mutex 避免重复启动。
- **极简托盘菜单**：右键托盘图标即可快速切换停靠位置（顶部 / 左侧 / 右侧）、触发一键清理内存、开关全屏自动隐藏、开关开机静默自启或退出程序。
- **无 UAC 静默开机自启**：通过 Windows 任务计划程序注册 `XiLanMonitor` 登录任务（最高权限运行，兼容笔记本电池开机），登录系统自动拉起且不弹 UAC 确认框。
- **灵活配置与便携模式**：默认将停靠位置、显示器、水平/垂直比例及全屏避让选项保存至 `%APPDATA%\XiLan\config.toml`；若 `xilan.exe` 同目录下存在 `config.toml`，则自动优先启用**便携模式**。

---

## 克制原则（Non-Goals）

为保持纯粹体验与极致轻量化，息澜明确**不做**以下功能：

- 不做音乐播放控制、歌词展示或音频频谱。
- 不做通知转发、剪贴板历史、文件暂存架、便签、天气、番茄钟或 AI 额度监控。
- 不做插件市场、第三方皮肤商店或任务栏强行注入嵌入。
- 不做定时自动清理或阈值自动清理内存（始终保留用户主动一键触发）。
- 不做硬件温度 / 风扇转速采集（不引入 WinRing0 等高风险内核驱动）。
- 不做冗余复杂的多页设置弹窗。

---

## 实测性能指标

`v1.0.3` 的文件大小取自 Windows x64 发行版。内存与 CPU 数据来自 Windows 11 上的隔离 Release 测试（150% 缩放，32 个逻辑处理器）。

| 指标维度 | 实测表现 |
| --- | --- |
| **二进制体积** | 单文件绿色 `.exe` 约 **663.5 KiB**（679,424 字节），零外部 DLL / Runtime 依赖；内嵌 10 档 16–256px 矢量导出图标、Windows **Segment Heap**、`PerMonitorV2` 与 `requireAdministrator` 清单 |
| **常驻内存占用** | 专用工作集中位数为侧栏冷启动静置 **7.48 MiB**，8 轮拖动和 4 轮开合后静置 **8.55 MiB**，收为气泡后静置 **7.64 MiB** |
| **静置 CPU 占用** | **< 0.05%**（静止停帧，仅 1Hz 采样刷新） |
| **显示与系统支持** | Windows 11 / Windows 10 20H2+，完整支持多显示器与高 DPI 缩放（100%–200%） |

---

## 快速开始

### 直接下载使用

1. 前往 [GitHub Releases](https://github.com/GitXMING/XiLan/releases/latest) 下载单文件版 `xilan.exe` 或压缩包 `XiLan-v1.0.3-win64.zip`。
2. 双击运行 `xilan.exe`，首次启动时在系统弹窗中确认管理员 UAC 授权（用于调用底层系统内存清理接口）。
3. 如需开启**便携模式**（将配置保存在程序同目录），只需在 `xilan.exe` 同目录下新建一个空的 `config.toml` 文件即可。
4. 如需开机免 UAC 静默自启，右键任务栏托盘图标勾选「开机静默自启（管理员）」。

---

## 本地源码构建

### 1. 准备编译环境（PowerShell）

推荐使用轻量的 `Rustup` + `LLVM-MinGW (UCRT)` 工具链，也完全支持 `MSVC`：

```powershell
winget install -e --id MartinStorsjo.LLVM-MinGW.UCRT --accept-source-agreements --accept-package-agreements
winget install -e --id Rustlang.Rustup --accept-source-agreements --accept-package-agreements
# 重开终端或刷新 PATH 后切换默认工具链：
rustup default stable-x86_64-pc-windows-gnullvm
```

> 若本地已安装 Visual Studio Build Tools，也可直接使用 `x86_64-pc-windows-msvc` 工具链编译。

### 2. 编译与测试

```powershell
cargo build --release
cargo test --release --lib
```

编译完成后，可执行文件位于 `target/release/xilan.exe`。

---

## 项目目录结构

```text
XiLan/
├── Cargo.toml
├── Cargo.lock
├── build.rs                      # 嵌入 app.manifest 与多尺寸图标资源
├── LICENSE
├── README.md                     # 中文主页文档
├── README_EN.md                  # 英文主页文档
├── assets/
│   ├── app.ico                   # 10 档（16–256px）应用与托盘图标
│   ├── app.manifest              # PerMonitorV2 + SegmentHeap + requireAdministrator
│   └── app.rc                    # Win32 资源脚本
├── docs/
│   └── images/                   # README 实机展示截图与图标
└── src/
    ├── main.rs                   # Windows GUI 入口与启动异常处理
    ├── lib.rs                    # 单实例保护、WinRT 初始化与主循环
    ├── config.rs                 # TOML 配置持久化（%APPDATA% / 便携模式）
    ├── state.rs                  # 灵动岛与侧边三形态状态机
    ├── cleaner/
    │   └── mod.rs                # NtSetSystemInformation 六项原生内存清理
    ├── monitor/
    │   ├── mod.rs                # 1Hz 后台采样线程与快照管理
    │   ├── cpu.rs                # GetSystemTimes 全局 CPU 利用率
    │   ├── memory.rs             # GlobalMemoryStatusEx 物理内存监控
    │   ├── network.rs            # GetIfTable2 活跃物理网卡网速聚合
    │   ├── gpu.rs                # DXGI 物理 GPU 过滤与 PDH 回退采集
    │   └── gpu/
    │       └── perflib.rs        # PerfLib v2 原生 GPU 引擎性能计数器采集
    ├── render/
    │   ├── mod.rs                # 按需渲染调度与静止停帧控制
    │   ├── composition.rs        # Windows.UI.Composition 实时模糊与裁剪
    │   ├── d2d.rs                # D3D11 / Direct2D 1.1 / DirectWrite 绘制引擎
    │   ├── spring.rs             # 二阶阻尼弹簧物理插值动画
    │   └── theme.rs              # Windows 深浅色与透明度设置读取及调色板
    └── platform/
        ├── mod.rs
        ├── window.rs             # 无边框透明置顶窗、DPI、拖拽磁吸与鼠标穿透
        ├── fullscreen.rs         # 500ms 前台全屏检测与自动避让
        ├── tray.rs               # Shell_NotifyIconW 托盘图标与右键菜单
        └── autostart.rs          # Task Scheduler 2.0 静默管理员开机自启
```

---

## 开源协议

本项目基于 [MIT License](./LICENSE) 开源，详见仓库根目录的 [LICENSE](./LICENSE) 文件。
