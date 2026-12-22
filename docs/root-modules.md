# ROOT 模块管理

参考项目：<https://github.com/mariusarva/skyward-pudding>

参考提交：`2759d8ed075a6ef0294f78c7e9b519dad4c40069`，累积补丁
`patches/skyward-pudding-v0.5.18.patch` 中的模块管理实现。原项目及移植后的代码按 GPL-3.0 分发。
这是针对本项目 0.5.1 界面与运行时的选择性移植，不需要应用整份 pudding 补丁。

## 入口与操作

首页 → **ROOT 模块管理**，位于“文件管理”下方，也可以从首页搜索 ROOT、Magisk、KernelSU、APatch、APM 或模块。

- data 未解锁时，页面只提供解密入口，不读取或修改模块。
- 合并显示 `/data/adb/modules` 和 `/data/adb/modules_update`，同一个 ID 只显示一次。
- 显示名称、ID、版本、作者、描述以及停用、待更新、待卸载状态。
- 支持搜索和分页，每页最多六个模块。
- 启用／停用通过移除／创建 `disable` 标记完成。
- 卸载需要滑动确认，通过 `remove` 标记安排在下次 Android 启动时执行，可以取消。
- 同一个模块同时存在于正式目录和待更新目录时，两处标记一起处理。

## 模块 ZIP 安装

在模块管理中点“安装模块 ZIP”选择文件，或在文件管理中长按 ZIP，在详情页选择“安装模块 ZIP”。
模块选择器不会将点击的 ZIP 送入 ROM 刷入流程；仍需在安装页滑动确认。

安装前检查 ZIP 根目录的 `module.prop` 及其中的模块 ID，普通 ROM ZIP 会被拒绝。
执行由已安装的 ROOT 管理器负责：

- Magisk：`/data/adb/magisk/magisk` 或 `magisk64`，调用 `--install-module <zip>`。
- KernelSU：检测 `/data/adb/ksu/bin/ksud` 或 `/data/adb/ksud`，使用内置 recovery 兼容安装器及现有 `/data/adb/ksu/bin/busybox`，不调用要求 Android 已启动的 `ksud module install`。

只有一个安装程序时自动选择；存在多个时可以明确选择。没有安装程序时显示原因。
APatch 可被识别为已安装的管理器，但模块 ZIP 安装页会明确提示在 Android 中安装，不提供滑动安装按钮。
这里没有附带 ROOT 管理器、自动修补 boot 或下载安装 ROOT。现有 Magisk／APatch APK 安装流程保持独立。

安装脚本在后台运行，界面保留最近 200 行输出，结束后显示真实退出结果并重新读取模块列表。
完整的已采集输出写到 `/skyward/run/root-module-install.log`（临时文件，重启丢失），同时进入内核日志。
捕获有行数及单行长度上限，以免异常输出耗尽 recovery 内存。
安装期间拒绝从界面返回或发起并行的刷入、擦除、重启等操作；无线文件传输服务暂停。

ROOT 管理器的 CLI 和模块自身的脚本必须支持 recovery 环境。编译通过不代表所有管理器版本和模块均可在 recovery 安装；失败会保留输出，不会改用“直接解压覆盖目录”的方式伪装成功。

## KernelSU recovery 安装

日志中的 `Android is Booting!` 来自 `ksud` 的 Android 启动状态检查，不是 ZIP 的安装脚本。
KernelSU 选项现在运行基于官方 shell 安装器适配的 recovery 流程，始终使用 `BOOTMODE=false`；
不会改写 `sys.boot_completed`，也不会将模块包伪装成 Magisk 安装。

- 安装器和 recovery 适配脚本通过 `include_str!` 嵌入程序，重新 clone 后无需额外下载或编译工具。
- 复用 Android 中 KernelSU 已部署的 BusyBox，真实执行 `customize.sh` 或旧式 `install.sh`。
- 从已挂载的 Android 分区读取 API 与架构，在子进程私有挂载命名空间中提供系统视图。
- 输出暂存于 `/data/adb/modules_update/<id>`，成功后设置活动目录的 `update` 标记，下次 Android 启动时生效。
- 安装前备份同 ID 的待更新目录；正常失败恢复备份。不会运行模块的 `service.sh`、`action.sh`。
- 同一文件系统中的私有工作区是 `/data/adb/.skyward-module-stage`，避免跨文件系统移动备份和大 ZIP 占用内存盘。
  若上次断电留下此目录，本次会明确报错并保留备份，不会自动删除。
- 元模块及其自定义安装流程仍需 Android；普通模块若主动要求 Android 服务，会保留真实失败结果。
- 模块脚本以 root 运行，目录回滚仅覆盖安装器管理的待更新目录，不能撤销脚本的任意外部副作用。

官方来源：`tiann/KernelSU` 的 `userspace/ksud/src/installer.sh`，提交
`6e2a78db1368620e0e8baddd5c954b4b784d6ac8`。源码及 GPL-3.0 许可证保存在
`crates/skyward-install/assets/root-modules/`，入口为 `src/root_modules/recovery.rs`。

2026-11-30 在 diting recovery 中验证用户原来的 `解除小米系统及反诈云控.zip`：
同一生产安装工作线程退出成功，模块属性、暂存文件和更新标记均已核对；Android 启动属性未改动。
此项验证覆盖 recovery 安装，尚未验证模块在 Android 启动后的功能。

## APatch APM 适配

APatch 识别路径为 `/data/adb/apd`，同时兼容 `/data/adb/ap/bin/apd`。
APM 使用 `/data/adb/modules` 和 `/data/adb/modules_update`，因此可以查看、搜索、启用、停用、安排卸载或取消卸载。
处理卸载和取消卸载时，若 APatch 工作目录存在，也会设置 `/data/adb/ap/update`，与其原有更新信号保持一致。
KPM 位于另一套内核模块管理流程中，本页面不加载、卸载或修改 KPM。

APatch 官方模块说明：<https://apatch.dev/apm-guide.html>。
适配时核对的官方源码提交为 `e5b8618de9679b98cdac2d8cc6778badf3371d4a`：

- `apd/src/defs.rs`、`APatchApp.kt`：目录和守护进程路径。
- `apd/src/module.rs`：APM 标记与更新语义；模块安装会检查 `sys.boot_completed=1`。
- `apd/src/event.rs`：Android 启动时合并更新和处理卸载。

官方不支持 recovery 安装 APM。本实现将这个限制同时落实到安装页面、确认操作和后端参数生成中；
选中 APatch 不会自动改用残留的 Magisk／KernelSU 安装程序，也不会伪造 Android 启动状态。
使用方法是先在正常 Android 的 APatch 管理器中安装 APM，再进入 Skyward 管理现有模块。

## 实现与兼容性

- `crates/skyward-install/src/root_modules.rs`：目录读取、标准标记、ZIP 校验、管理器检测与安装工作线程。
- `crates/skyward-ui/src/app/modules.rs`：模块状态、选择、确认、任务结果和界面行为测试。
- `crates/skyward-ui/src/pages/root_modules.rs`：列表、详情、搜索和安装页面。
- `crates/skyward/src/ui.rs`：工作线程事件、日志、data 和并行任务检查。
- UI 的导航、文件选择、首页、搜索索引及语言目录增加对应接线。

没有增加 Cargo 依赖、机型配置开关或 GitHub Actions 步骤；支持默认带 Wi-Fi 编译和 `--no-default-features` 编译。
新文案提供简体中文、繁体中文和英文，其他已支持语言暂时使用英文。
目录操作固定已打开的目录描述符，不跟随模块目录、module.prop 或标记文件的符号链接，不接受包含路径跳转的模块 ID。

## 重新构建

需要先重新构建 Android 程序，再运行原来的 `skyward-pack recovery` 命令；只重新打包会继续嵌入旧程序。

```bash
cd /home/skyward-diting
export PATH=/root/.cargo/bin:$PATH
ANDROID_NDK_HOME=/home/ndk29/android-ndk-r29 CARGO_BUILD_JOBS=2 \
  cargo ndk -t arm64-v8a --platform 30 build --locked --release -p skyward
```

关闭 Wi-Fi 的机型在上述命令最后加 `--no-default-features`，随后仍用对应机型的 stock、config 和 system-init 参数打包。
