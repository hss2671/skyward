# MIX 2S / polaris：解密适配记录

当前源码的设备配置已启用内置 NTFS-3G。使用重新编译的打包器时，下文历史命令中的
`--ntfs3g target/ntfs3g` 可以省略。

## Axion 2.8 解密失败与 2026-12 版本环境（2026-12-28）

`20261228-184724` 日志显示：默认硬件服务（`hwservicemanager`、`qseecomd`、Keymaster 3、Gatekeeper）均已注册，`ro.build.version.release` 读取到已安装 Axion 的 16，但 `ro.build.version.security_patch` 尝试写入已安装系统的 `2026-07-01` 时被只读属性拒绝；随后 `Keymaster 3 in-memory key upgrade` 返回 `-38`，`/data` 未打开。当前镜像仍使用 `2026-04` 的启动头与 stock 属性（`0x200001a4`、`2026-04-01`），无法满足 Axion 2.8 的 `2026-07` 版本要求。

已将 `polaris/recovery-419-legacyice-base-noauth.img` 的版本环境改为 `Android 16 / 2026-12`：

- 启动头 `os_version`：`0x200001a4` → `0x200001ac`；
- `prop.default` 的 `ro.build.version.security_patch`（两处）与 `ro.vendor.build.security_patch` 改为 `2026-12-05`；
- `ro.secure=0`、`ro.adb.secure=0`、`ro.debuggable=1`、内核 `dc1231d9012493a2...`、其余 597 个 ramdisk 条目保持不变；
- 修改后的 SHA-256：`4a68dceea96252d43afb3c5c1528e610e4048df9863d1887abb93540471d37ee`（41,504,768 字节）；
- 原 2026-04 免授权底包备份为 `polaris/recovery-419-legacyice-base-noauth-202604.img`（SHA-256 `e0538376...`）；`tools/patch-polaris-base-version.py` 记录并验证了本次修改，报告在 `polaris/recovery-419-legacyice-base-noauth-20261205.json`。

待实机验证候选：`target/skyward-polaris-20261205-noauth.img`，50,544,640 字节，SHA-256 `7ce6b8e53fb831ab1a8bdb4cef34944fc761ec3cbe462e4b76cab2e11084e86c`；启动头 `0x200001ac`、内核 legacy ICE、属性 `release=16 / security_patch=2026-12-05`、ADB `0/0/1`、主程序含 Wi-Fi feature。注意 `tools/build-polaris-exthm10.sh` 的底包 SHA-256 校验已同步更新为 `4a68dcee...`；`target/stock/polaris/` 下的旧副本仍是 2026-04 版本。

## PixelExperience Plus 11 无法解密（2026-12-28）

`20261228-133129` 的三份日志中，镜像已匹配 `polaris_a11_qsee_runtime_libs` profile，但 `hwservicemanager`、`qseecomd`、Keymaster 3 和 Gatekeeper 均未出现注册日志；随后反复报 `legacy FBE: look up ... IKeymasterDevice/default: the other side is gone`，`/data` 无法打开。

根因不是 Keymaster 版本或 ROM 本身：该 profile 的第一条 service 是一次性 shell 检查 `test -x /cust/bin/hwservicemanager && { test -e /system/system_ext || ln -s /cust /system/system_ext; }`。PixelExperience 11 的 system_ext 位于系统分区内，`/cust` 下没有 `hwservicemanager`，该命令以退出码 1 结束；Skyward 对失败的一次性 service 会中止本次 `bring_up`，后续 `hwservicemanager`、`qseecomd`、Keymaster 和 Gatekeeper 因此完全没有启动。

修复：`devices/polaris.toml` 中该 profile 命令改为 `if test -x /cust/bin/hwservicemanager; then test -e /system/system_ext || ln -s /cust /system/system_ext; fi`，条件不满足时也返回 0。重新打包后的候选为 `target/skyward-polaris-exthm10-noheader-noauth.img`，大小 50,540,544 字节，SHA-256 `7c45198c07ce40b90573f05220bf16c84dc9f231afb2b56ae1f92e178b4433a8`；其余属性与免授权 ADB 配置不变，尚未实机验证。旧候选 `8db557e9...` 及更早的候选不含此修复。

## ADB 免授权 root 连接（2026-12-27）

本节为 12-27 早期记录，其中 `preserve_stock_properties = false` 和删除版本属性的常规输出已被下方 12-28 方案取代：保留 stock 版本属性，只改三项 ADB 属性。

- 原厂 `/system/bin/adbd`（动态 ARM64，SHA-256 `e26e741bbb1a...`）在未授权模式下要求主机公钥，并按 `ro.secure=1` 降为 shell；反汇编确认 `auth_required = GetBool("ro.adb.secure", false) && GetBool("ro.adb.secure.recovery", true)`，`should_drop_privileges()` 读取 `ro.secure`。因此上述三个属性足以让 stock adbd 免授权并以 root 启动，无需替换 adbd 或修改 SELinux。
- `tools/build-polaris-exthm10.sh` 仍核对 `system/bin/adbd`、`adb_keys` 与底包一致，并检查输出属性（保留版本属性并含三项免授权 ADB 属性）。
- `tools/polaris-adb-noauth-image.py` 不再参与常规构建；它只用于一次性把原始底包的三个 ADB 键改成 `0/0/1`，生成已就绪的 prepared base。
- 配置中已将 LOS 18.1 与 exthm 11 两套 Android 11 服务方案合并为 `polaris_a11_qsee_runtime_libs`。合并后不再按 incremental、安全补丁或 Lineage 属性精确区分，而是按 fingerprint、Android 11 和 vendor 文件匹配；其他复用同一指纹和 vendor 布局的 Android 11 移植包也会命中该方案，尚未做新的实机验证。exthm 10 独立保留。
- 已生成候选 `target/skyward-polaris-exthm10-share-adb-noauth.img`（50,638,848 字节，SHA-256 `72143702ace2af64e1aa32079a56950fb6b81bb32bc4ccd0caef9892dd2f9c8e`）。离线回读确认：内核与底包一致（`dc1231d9012493a2...`）、stock adbd 未变、615 个 ramdisk 条目除 `prop.default` 外全部一致、无尾部数据。
- 待验证：上述候选尚未 `fastboot boot` 或刷入实机。预期行为：任意电脑执行 `adb devices` 直接显示 `device`，`adb shell id` 返回 `uid=0(root) gid=0(root)`，`getprop ro.secure`/`ro.adb.secure`/`ro.debuggable` 为 `0`/`0`/`1`。Recovery 启动期间任何 USB 主机都可获得 root shell；不需要时使用保持 stock 属性的镜像。

### exthm 10 无启动头方案：保留 stock 版本属性（2026-12-28）

`target/skyward-polaris-exthm10-noheader-noauth-20261227.img` 的日志中 APEX、hwservicemanager、qseecomd 就绪，但 Keymaster 3 反复 `Configure failed` / `SIGABRT`，20 秒内未注册，`/data` 因 `Keymaster 3 is not registered` 无法打开。原因不是启动头本身：该镜像删除了 `prop.default` 的三项版本属性，运行时便采用已安装 exthm 10 的 `10 / 2020-08-05 / 2020-05-01`，与保留的 stock 启动头 `0x200001a4`（Android 16 / 2026-04）不一致，Keymaster Configure 拒绝。

历史成功日志 `recovery-unlock-confirmed.log` 与 `recovery-rebuilt-testboot.log` 同样使用 stock 启动头 `0x200001a4`，但 `prop.default` 保留 stock 版本属性（`release=16`、`security_patch=2026-04-01`、vendor `2020-12-01`），运行时回填因只读属性被拒；随后 Keymaster 3 注册，公共密钥 `GCM begin -62` 后 `upgradeKey accepted`，`/data` 打开且文件传输指向 `/data/media/0`。因此不改启动头也能解密，前提是保留与启动头匹配的 stock 版本属性。

当前处理：

- `devices/polaris.toml` 设 `preserve_stock_properties = true`，保留完整 `prop.default`（含版本属性）；
- 底包现在有两个逐字节一致的副本：`polaris/recovery-419-legacyice-base-noauth.img` 和 `target/stock/polaris/recovery-419-legacyice-base.img`（41504768 字节，SHA-256 `e053837639e6eff9554012ffdf8a83cf9f9f6a6a1b41c8aa87814ebbfdaae486`）。它由原始底包一次性派生，内核/启动头不变，仅把 `prop.default` 的 `ro.secure`、`ro.adb.secure`、`ro.debuggable` 改为 `0/0/1`，其余属性和 ramdisk 条目不变。原始未修改底包备份为 `polaris/recovery-419-legacyice-base-stock.img`（SHA-256 `ddd409b68b0d3d887ef5500459ae380136ae3323cad96cd50c2870bd51ca3920`）；`target/stock/polaris/` 下同名底包已被替换为免授权版本，因此 README 的官方打包命令直接沿用该路径也不会丢失免授权 ADB。
- 打包不使用 `--boot-header-source`，沿用 prepared base 的启动头；
- `tools/build-polaris-exthm10.sh` 直接用 prepared base 打包，**不再调用 Python 后处理**；并校验版本属性仍在、ADB 三项为 `0/0/1`、原版 `adbd` 和单个 `adb_keys` 符号链接不变。

新候选 `target/skyward-polaris-exthm10-noheader-noauth.img`：50,540,544 字节，SHA-256 `8db557e9778b481ad9ae3832e0a0a1ca2864831f7d35142c23bb77107d3e2591`；启动头 `0x200001a4` 未改，内核 SHA-256 `dc1231d9012493a2...` 与底包一致，`prop.default` 含 stock 版本属性与 `ro.secure=0`、`ro.adb.secure=0`、`ro.debuggable=1`。尚未实机验证；此前删除版本属性的无头候选不应再使用。后续重新编译只需重跑 `tools/build-polaris-exthm10.sh`，无需再次运行 Python（`cargo clean` 后需重建 `system-init`，但 prepared base 在 `polaris/` 下不受影响）。

### exthm 10 解密修复后的免授权 ADB 镜像（2026-12-27 23:42）

`target/skyward-polaris-exthm10-rom-version-test.img` 的实机日志（内核 `4.19.325-cip130-st14-perf-skyward-legacyice`）显示 `prop.default` 仍保留 stock 的 `ro.secure=1`、`ro.adb.secure=1`、`ro.debuggable=0`；这来自 `--test-boot-out` 路径保留 stock 属性的设计，因此 `init.svc.adbd` 虽为 `running`、`sys.usb.config=mtp,adb`，但 adbd 仍要求主机公钥并降权，表现为 ADB 无法正常使用。该测试镜像不含密钥文件，`adb_keys` 仍只是指向 `/product/etc/security/adb_keys` 的符号链接。

以同一已验证内核底包和 exthm 10 启动头生成正常 `--out` 镜像后，免授权 root ADB 与 exthm 10 解密条件可同时保留：

```bash
target/release/skyward-pack recovery \
  --stock target/stock/polaris/recovery-419-legacyice-base.img \
  --boot-header-source target/diagnostics/polaris-exthm10-rom-version/rom-boot.img \
  --partition-size 67108864 \
  --binary target/aarch64-linux-android/release/skyward \
  --system-init target/system-init/aarch64-linux-android/release/system-init \
  --config devices/polaris.toml \
  --font resources/fonts/MiSansVF-lite.ttf \
  --mono resources/fonts/KirkMono-Regular.ttf \
  --mono-license resources/fonts/KirkMono-OFL.txt \
  --out target/skyward-polaris-exthm10-noauth-20261227.img
```

候选 `target/skyward-polaris-exthm10-noauth-20261227.img`（50,540,544 字节，SHA-256 `e8ce1119299cf36bedb9728e8d2a5c99718e66e021129acddb5c44ff4a0a6f04`）离线核对：

- 内核与底包一致（`dc1231d9012493a2...`，`4.19.325-cip130-st14-perf-skyward-legacyice`）；启动头 `os_version` 为 `0x14000148`（Android 10 / 2020-08），其余字段与底包一致，仅启动头中 `ramdisk_size`、`os_version` 和 boot id 变化；
- 除 `prop.default` 外，615 个 ramdisk 条目与可解密的 `skyward-polaris-exthm10-rom-version-test.img` 逐项一致；
- `prop.default` 不再含三项版本属性，并包含 `ro.secure=0`、`ro.adb.secure=0`、`ro.debuggable=1`、`ro.ota.allow_downgrade=true`；`system/bin/adbd` 与底包一致（`e26e741bbb1a...`），`adb_keys` 仍为原符号链接；
- 尚未在手机上验证；预期 `fastboot boot` 后既可按 exthm 10 原密钥解密，也可让任意电脑免授权执行 `adb shell` 得到 root。

## Axion 2.8 安装状态下，legacy ICE 底包复测失败

日志目录 `20261225-011502` 的失败内核为 `4.19.325-cip130-st14-perf-skyward-legacyice`。实机只读核对 `/system_root/system/build.prop`，确认已安装的是 Axion 2.8（增量 `1786340364`），系统和 vendor 补丁均为 `2026-07-01`。`device.txt` 中 `1777658484` 来自 recovery 属性，不能用来判断已安装 ROM。QSEECom 监听已就绪，Keymaster 3 的 `Configure failed` 出现 30 次，未注册服务；16 次打开 data 因 `Keymaster 3 is not registered` 停止，未验证锁屏凭据。此前 AviumUI 16.2.1 的成功不适用于这一组合。MIUI 12.5.1 使用独立底包。

已从本机 `recovery-419-nativeice-base.img` 打包 `target/diagnostics/polaris-recovery1-independent/skyward-polaris-recovery1-pfk-off-control.img`。它不使用 Axion boot。与授权 ADB 的 legacy ICE 对照相比，ramdisk 和附带的设备树逐字节一致，内置配置差异为 `CONFIG_ENABLE_LEGACY_PFK` 关闭，并保留原补丁信息、SELinux 和 ADB 授权。这里只确定了内核配置差异，尚未证明 PFK 是故障原因。已在同一台 MIX 2S 上通过 `fastboot boot` 临时启动该候选。实机确认旧 PFK 关闭、`CONFIG_QTI_CRYPTO_TZ_LEGACY_ICE=y`、SELinux 为 Enforcing、`ro.adb.secure=1`，recovery 保留 Android 16 / `2026-04-01`。QSEECom 就绪后 Keymaster 3 和 Gatekeeper 均实际注册（启动后约 8.7 秒和 8.8 秒），当前日志没有 `Configure failed` 或 `SIGABRT`。实机在同一会话点击「打开 data」后，截图和实时日志一致：Keymaster 3 的 `begin` 进入 `KEY_REQUIRES_UPGRADE` 分支，随后 `upgradeKey` 返回 `-38`。这发生在尝试用旧版挂载方案前，也早于用户凭据验证。工具记录到相同错误 32 次（日志行数，不代表点击次数），`/data` 未挂载。已安装 Axion 的 system/vendor 补丁信息为 `2026-07-01`，与该 recovery 的 `2026-04-01` 不同；原因待有真实兼容版本信息且可溯源的底包验证，不能从 `-38` 单独推断。此候选只验证了密钥服务启动，不作为解密修复或默认底包。未刷写、未格式化。

## 历史验证：Axion 解密不要求 Axion boot 内核

2026-11-26 的 v0.5.1 成功记录确认：候选从 Avium legacy ICE 底包打包，构建时逐字节核对内核与底包相同；实机在输入正确锁屏凭据后，原有内部存储文件可见。在项目 target 和备份目录里未找到原 v0.5.1 成品，此结论来自当时的打包校验和运行记录。

2026-12-24 的 v0.6.1 也成功解锁了同一 Axion 2.8 构建。现存成功镜像哈希与实机验证记录相符，内核与本机 Avium legacy ICE 底包一致，与 Axion 原生内核不同。旧的 v0.6.1 A/B 记录中，两份临时镜像的内核、ramdisk 与 Skyward 配置相同；保留 Avium 4 月原版镜像头的对照在 Keymaster `Configure` 阶段失败。历史成功候选携带 7 月版本信息，但这不代表候选实际包含 7 月安全更新。因此，现有证据不支持把 Axion boot 作为必需条件，也不支持将故障归因于 0.6.1 升级。未改动的 `recovery1.img` 仍保留 4 月版本信息，不能视为已复现实机成功；不将仅更改版本标识的诊断镜像纳入默认构建。

## `recovery1.img` 独立底包：本地候选复核

检查了项目、诊断目录及备份中的 104 个 Polaris 镜像路径。能解析且镜像头标记为 2026-07 或更晚的文件只出现两种内核：Axion 原生内核（哈希前缀 `9ee8b43b63a2abf7`）和此前的 Avium legacy ICE 内核（`dc1231d9012493a2`）。后者与已知 4 月 legacy ICE 底包的内核逐字节一致；文件头有 7 月标记并不能证明实际包含相应更新。此次未找到来源可核实的独立新底包。

离线组合 `polaris/recovery.img` 的内核及随附设备树与 `polaris/recovery1.img` 的 ramdisk，确认 `skyward-pack boot` 保留 ramdisk 输入的原镜像头，结果仍标记为 2026-04，内核与此前的 Axion 内核对照逐字节一致。它不满足独立底包要求，也不是新的实机解密结果。这份组合未启动，未改默认配置。手机仍可正常进入 Android。

## 以 recovery1.img 为基础打包，不依赖 Axion

推荐沿用本机已验证的 Polaris 4.19 legacy ICE 内核和 `polaris/recovery1.img` 的 Avium ramdisk。用 `skyward-pack boot` 组合后，输出与此前在 AviumUI 16.2.1 上成功解锁所用的原始底包 **逐字节一致**，原始 SHA-256 `ddd409b68b0d3d887ef5500459ae380136ae3323cad96cd50c2870bd51ca3920`（当前原始底包已备份为 `polaris/recovery-419-legacyice-base-stock.img`；`target/stock/polaris/recovery-419-legacyice-base.img` 已改为免授权 ADB 版本，见顶部 12-28 记录）。不需要 Axion 内核或其他 Axion 文件，保留真实的 Android 16 / 2026-04 版本信息。直接打包未经修补的 `recovery1.img` 也能出图，但用的是另一份内核，不能沿用该成功结论。

在 `/home/skyward-diting` 中，沿用原来的 Skyward ARM64 编译命令，再执行：

```bash
cargo build --release -p skyward-pack
./target/release/skyward-pack boot \
  --kernel /home/skyward-diting-backups/polaris/polaris-recovery1-legacyice-base.img \
  --ramdisk polaris/recovery1.img \
  --out target/polaris-recovery1-legacyice-base.img
./target/release/skyward-pack recovery \
  --stock target/polaris-recovery1-legacyice-base.img \
  --partition-size 67108864 \
  --binary target/aarch64-linux-android/release/skyward \
  --system-init target/system-init/aarch64-linux-android/release/system-init \
  --config devices/polaris.toml \
  --font resources/fonts/MiSansVF-lite.ttf \
  --mono resources/fonts/KirkMono-Regular.ttf \
  --mono-license resources/fonts/KirkMono-OFL.txt \
  --adb-key /mnt/c/Users/Administrator/.android/adbkey.pub \
  --test-boot-out target/skyward-polaris-recovery1-legacyice-test.img
```

如果没有更新 `recovery1.img`，可以跳过 `boot` 命令，直接把备份中的 `polaris-recovery1-legacyice-base.img` 作为 `--stock`。`--adb-key` 只接收电脑公钥；换电脑时换成对应的 `adbkey.pub`。

原版 `recovery1.img`、修复底包和本轮两份测试镜像均在 `/home/skyward-diting-backups/polaris`。推荐的 `skyward-polaris-recovery1-legacyice-tempboot.img` 使用新编译的 Skyward，已离线核对内核、启动头、`prop.default`、SELinux 策略和授权 adbd。这个新镜像尚未实机解锁，先通过 `fastboot boot` 在目标 ROM 上验证。已有 MIUI 12.5.1 实机记录使用的是另一套底包，不代表这里的组合已经兼容任意 ROM。

## Axion 2.8：原生内核与 Avium ramdisk 对照

当前安装包是静态分区版，增量 `1786340364`，系统补丁 `2026-07-01`。以已经验证能启动的 AviumUI 16.2.1 ramdisk 为基础，第一轮仅切换到 Axion ZIP 内原生 `4.19.325-cip135-st19-perf-g68473250d525-dirty` 内核和随内核附带的 DTB。继续保留参考镜像的 4 月版本信息时，QSEECom、Keymaster 3 和 Gatekeeper 均注册；这轮只验证服务启动。

第二轮仍用同一内核、ramdisk 和 SELinux 策略，系统版本信息与 Axion ZIP 的 boot header/OTA 元数据一致（Android 16 / `2026-07-01`）。Keymaster 3 与 Gatekeeper 仍注册。实机从 Skyward 输入锁屏凭据后，锁定用户列表为空，且 MTP 提供 `/data/media/0`。ADB 已授权，`ro.adb.secure=1`，且 SELinux 为 Enforcing。未刷写 recovery、未格式化 data。日志中的 vendor 补丁只读属性拒绝仍存在，本轮不改它；这不妨碍该组合的实机解锁。

这轮镜像位于 `target/diagnostics/polaris-axion-kernel-avium-ramdisk-control/skyward-polaris-axion-native-version-tempboot.img`，SHA-256 `a644ca7e88d3f295fd844a849ceaee855e8112a463e7dddc91789144e95483fa`。它仅用于 `fastboot boot`。打包时直接使用 `polaris/recovery1.img` 会重新带入 Avium 内核，不会复现该对照。保留 MIUI、AviumUI 和其他机型的现有配置；本轮只验证当前 Axion 2.8 的启动和解锁。共享诊断日志前请去除凭据，已保存的本轮日志副本已脱敏。

## Axion 2.8：Skyward 0.6.1 / 4.19 实机验证（2026-12-24）

在同一台 MIX 2S、Axion 2.8 增量 `1786340364` 上，`target/skyward-polaris-axion28-202607-419-v061-20261223.img` 经 `fastboot boot` 临时启动。无锁屏密码时，用户确认原有文件可见。设置锁屏密码后重新测试，锁定用户列表从 `[0]` 变为 `[]`，Skyward 提供 `/data/media/0`，用户再次确认原有文件可见。镜像为 47,591,424 字节，SHA-256 `fa64d3aec0516d7b4c266e5d18cf0aeb65665ddc5014d0e35cf3abeb9705be2b`。没有刷写 Recovery、格式化或更改 SELinux 配置。

测试底包和 4 月的 legacy ICE 底包相比，内核、ramdisk 及其余内容一致，仅镜像头的补丁月份不同。这个结果确认了凭据解锁在测试组合上可运行，无法证明底包实际包含 7 月补丁，也不能把改日期当作正式修复。

用户提供的 AviumUI 16.2.1 OTA ZIP 不含独立 `recovery.img`，安装脚本将包内 `boot.img` 写入 boot 分区。OTA 元数据、`boot.img` 镜像头分别显示 `2026-04-01`、`2026-04`。ZIP 的 `boot.img` 与项目 `polaris/boot.img` 逐字节一致，与 `polaris/recovery1.img` 的内核也一致，但两份镜像的 ramdisk 不同。`polaris/recovery1.img` 的完整哈希与 4.19 legacy ICE 底包清单记录的原始输入一致；清单曾使用 `polaris/recovery.img` 这一文件名，现在该名称对应另一份镜像。

已用保留 AviumUI 原始版本信息的 4.19 legacy ICE 底包打包 0.6.1 对照镜像。两份最终镜像只有镜像头补丁月份不同。对照在当前 Axion 上临时启动成功，但 Keymaster 3 反复以 `SIGABRT` 退出，20 秒内未注册密钥服务，未进入锁屏凭据验证。补采确认 `configure` 每次传输成功（`ret=0`），安全端返回 `-38`（`INVALID_ARGUMENT`）；日志没有标明具体无效参数。详见 `target/diagnostics/polaris-avium-base-axion-control-m2xg7x3n/runtime-20261224-002822/result.md`。

保留当前 `polaris.toml` 后续的格式化设置和已有 SELinux 配置。测试镜像里的配置早于这些格式化调整，因此本次只验证启动与文件访问，不代表格式化路径也已验证。AviumUI 仍沿用它自己的已验证组合。

日志：`target/diagnostics/polaris-axion-v061-20261223/runtime-verify-20261223-235817/result.md`（无密码）；`target/diagnostics/polaris-axion-v061-20261223/runtime-credential-20261224-000746/result.md`（有密码）。

补充来源核对：5 月 AviumUI 与本机 Axion 2.8 安装包都使用静态分区。`polaris/recovery1.img` 匹配 AviumUI 4.19 legacy ICE 底包的原始输入；`polaris/recovery.img` 已用 SHA-256 确认为当前 Axion ZIP 内的 Recovery。公开 AviumUI 内核源码可追溯到 `31d0b8099432`，但同组织公开的设备公共配置仍使用 Retrofit Dynamic，不可直接重建 5 月静态版。详见 `target/diagnostics/polaris-static-source-provenance-20261224/result.md`。

公开设备树对照：`polaris-avium/device_xiaomi_polaris` 的 4.19 / 64 MiB / v1 封包配置可参考，公共 `init.qcom.recovery.rc` 已与静态底包原文件逐字节一致。其 `fstab.qcom` 使用逻辑分区、EROFS vendor 及 `logdump` 挂载 `/metadata`，不适用于本机 5 月静态版；保留原包的实体 `system`、`vendor`、`cust` 挂载。详见 `target/diagnostics/polaris-static-ota-layout-20261224/public-device-tree-comparison.md`。

## 多套 ROM 服务启动方案

MIX 2S 的配置可加入多个 `[[service_profile]]`。每套填写 `name`、已安装 ROM 的
`fingerprint`（`ro.build.fingerprint`）、`incremental`（`ro.build.version.incremental`）
以及 `vendor_files`（应存在于 `/vendor` 的服务声明和程序）。两项构建属性都要匹配；
有些移植 ROM 会沿用旧版官方指纹。还可用 `when = [{ property = "ro.某属性", value = "值" }]`
检查已安装 ROM 的其他只读属性。该方案下按依赖顺序填写 `[[service_profile.service]]`，
字段与原有 `[[service]]` 相同。这是完整的替代列表，包括该 ROM 所需的公共启动步骤；
它与原 `[[service]]` 列表不会叠加。仅检查 vendor 文件是否存在，不会执行 vendor init 脚本。

没有精确匹配时沿用原有 `[[service]]`。匹配到已知版本但缺少所需文件时，日志会列出
缺失项并停止本组启动。服务启动失败后不会换另一套方案重试。先确认 Keymaster 和
Gatekeeper 注册、用设备上的真实锁屏凭据验证文件可见，再把该 ROM 的方案加入设备配置。
目前 `polaris.toml` 尚未启用 Axion 专用方案；这个配置功能不会改变已打包镜像的启动信息。

实机 Axion 2.8 沿用旧版 MIUI 的指纹，已安装 ROM 的增量版本为 `1786340364`，且有
`ro.axion.device=polaris`。使用相同指纹的两套测试方案临时启动后，日志确认选中
`axion-selection-test`；保留原启动命令时，Keymaster 3 仍报 `Configure failed`。
这项实验仅验证方案选择；上方实机解锁使用的是没有 Axion 专用 `service_profile` 的候选。

## AviumUI 16.2.1：Skyward 0.6.1 / 4.19 回归验证（2026-12-23）

12 月 22 日 23:12 的失败日志显示 Keymaster 3 启动时报告 `Configure failed` 并退出。随后打包的候选使用 4.19.325 legacy ICE 内核，启动头与本机 AviumUI 16.2.1 的 `polaris/boot.img` 一致。候选镜像内的设备配置与此次核对时的 `devices/polaris.toml` 一致。

12 月 23 日通过 `fastboot boot` 在 MIX 2S 上验证：Keymaster 3 正常运行，`/data` 挂载成功，没有仍锁定的用户存储，文件传输指向 `/data/media/0`。用户确认原有内部存储文件可见。这次未刷写 recovery、未格式化 data，也未重新构建内核或修改解密代码。验证范围仅为当前这台设备的 AviumUI 16.2.1。

- 已验证镜像：`target/skyward-polaris-avium16-202604-419-wifi-20261222.img`（50,499,584 字节）。
- SHA-256：`91a854bc2b9c2ff378fd62bc9e8b85cd4a4e5fe5a1fcb1122ac23db5f4d1117a`。
- 实机日志：`target/diagnostics/polaris-avium-20261223/`；实际打包参数记录在 `target/diagnostics/polaris-avium-20261222/build-avium-candidate.sh`。

## Wi-Fi 错误 22 与无线传输（2026-11-30，完整镜像临时启动已验证）

当前完整 v2 镜像已通过 fastboot boot 在 MIX 2S 上启动。用户确认 Wi-Fi 可扫描并连接、触摸正常；关闭后重新开启仍可连接，同一网络浏览器能够打开无线传输网页。安装前完整服务退出流程或 ROM 安装尚未验证。日志 2026-12-26 显示：AviumUI 16.2.1 ZIP 已被识别，启动安装前的 WLAN 关闭触发 modem subsystem restart。为避免再现设备重启，polaris 现在在 Recovery 启动时默认保持 Wi-Fi 关闭；安装前不再下电正在运行的 Qualcomm modem，若 WLAN firmware services 已启动则安全拒绝开始安装，提示重启 Recovery 并保持 Wi-Fi 关闭。其他机型保持既有行为。

原错误为向 /dev/wlan 写入三个字节 ON 加 NUL 时返回 EINVAL（错误 22）。写入长度符合驱动要求；实际缺少共享调制解调器固件所需服务、远程存储和 RFS 环境。仅加入 cnss-daemon 不能解决依赖。现在仅在 wlan.qcom_remote_storage=true 的 polaris 上，按顺序启动 qrtr-ns、vndservicemanager（参数 /dev/vndbinder）、pd-mapper、tftp_server、rmt_storage、pm-service 和 cnss-daemon，随后启动 DSP/WLAN 和 supplicant。ROM 安装防护确认这些服务从未启动后才退休安装服务；如果 modem/WLAN 服务已启动则安全拒绝安装，避免停止供电客户端时触发 modem subsystem 重启。polaris Recovery 启动后不再自动开启 Wi-Fi，须保持关闭再开始 ROM 安装。

rmt_storage 使用 modemst1/modemst2/fsc/fsg 的限额 tmpfs 副本，写请求只落在 RAM。它运行于独立挂载命名空间，整个 /dev/block 被屏蔽，仅暴露四个 loop 节点。tftp_server 的 persist/RFS 写目录也位于 RAM。实机检查 rmt_storage 的四个分区描述符均为主设备号 7 的 loop，挂载命名空间与 init 不同。不得取消隔离，亦不得直接针对真实 NV 分区启动 rmt_storage。

第一份完整候选暴露了旧 SELinux 策略拒绝 kernel -> recovery:fd use 的问题，导致 loop I/O 错误和 modem fatal。v2 复用已有 recovery.apex_loop_context=u:r:su:s0，仅通过一次性 wlan-ram-loop 助手在该域打开 tmpfs backing；主界面和固件服务保持原上下文。可写 loop 接口拒绝非普通文件、符号链接和非 tmpfs backing，且在启动供电客户端前先测试读取。v2 日志中 modem fatal、loop I/O 错误及该类回环 FD 拒绝均为 0。

当前安装系统为 Android 11，实际使用 HIDL supplicant；早先离线 boot 来自 AviumUI 16.2.1，使用 AIDL。service=auto 现在读取已安装 vendor VINTF manifest，并预登记对应服务名称，避免用 recovery 自身 SDK 或固定 Android 16 名称推断。其他 ROM 的扫描、连接和文件传输仍需分别验证。

最终候选：target/skyward-polaris-wifi-rmt-v2-20261130.img，50,278,400 字节（47.949 MiB，小于 64 MiB），SHA256 a97d0aa74970b41bf176bdb4a08a3897f4de21f8ce39f4428769dee0974d01bf。镜像内主程序、配置、system-init 与构建输入一致；实机主程序和配置哈希亦匹配。保留已验证的 legacy-ICE 内核，SHA256 dc1231d9012493a2f60af33196cd655ce24ee7520cb34de3c2ed3253ea1f08d1，版本头仍为 16.0.0 / 2026-07-01。本轮未改变解密代码、触摸/振动配置或其他机型配置；当前镜像中的内部存储解锁尚未单独回归。

重新编译时必须保留默认 wifi 功能，不要追加 `--no-default-features`。以下命令使用本机已有 lite 字体、NTFS 包、system-init 及已修复底包；新环境需先按项目文档准备这些输入：

```bash
cd /home/skyward-diting
export PATH=/root/.cargo/bin:$PATH
export ANDROID_NDK_HOME=/home/ndk29/android-ndk-r29
CARGO_BUILD_JOBS=2 cargo build --locked --release -p skyward-pack
CARGO_BUILD_JOBS=2 cargo ndk -t arm64-v8a --platform 30 build --locked --release -p skyward

target/release/skyward-pack recovery \
  --stock target/stock/polaris/recovery-419-legacyice-base.img \
  --partition-size 67108864 \
  --binary target/aarch64-linux-android/release/skyward \
  --system-init target/system-init/aarch64-linux-android/release/system-init \
  --config devices/polaris.toml \
  --font resources/fonts/MiSansVF-lite.ttf \
  --mono resources/fonts/KirkMono-Regular.ttf \
  --mono-license resources/fonts/KirkMono-OFL.txt \
  --ntfs3g target/ntfs3g \
  --out target/skyward-polaris-wifi-rmt-v2-20261130.img
```

验证记录：47 项 skyward-config 测试、3 项 service_control 测试、Android arm64/API30 默认 Wi-Fi release 构建与关闭默认功能的 check 通过。Clippy 非严格模式通过，既有 fileserve 告警保留；严格模式受已有 avb/root_modules 告警阻断，不应记作全绿。镜像容量、header、内核及内容核对通过。日志、构建输出及镜像核对结果位于 target/diagnostics/polaris-wifi-error22-20261130/。本次 9 个源码/配置/说明文件清单在 target/github-sync-polaris-wifi-20261130.txt，无空行、不含镜像或 NV 数据。新 clone 需另行准备命令中的底包、字体、NTFS 程序及 system-init。

## 氢 OS Android 11：cust 挂载失败阻断密钥服务（2026-11-27）

`20261127-140632` 日志中，首次启动在挂载 `cust` 时出现 `EXT4-fs (sda18): can't mount with data=, fs mounted w/o journal`，继而 `devices not brought up`。`bring_up` 在该处返回，尚未挂载服务依赖的 APEX 或启动 hwservicemanager、qseecomd、Keymaster 3 和 Gatekeeper，解密因此报告 `IKeymasterDevice/default: the other side is gone`。这次尚未进入密钥验证，不能据此判断密码错误或日期不匹配。

修复在 `polaris.toml` 的 `/cust` ext4 条目：移除强制 journal 模式 `data=ordered`，保留 `ro,nosuid,nodev,barrier=1`。仅调整该分区，data/cache 的挂载参数和 Axion 的 cust EROFS 条目均保留。配置测试增加无强制 journal 模式的回归检查；未改动运行时解密代码、密钥或安全补丁日期。

当前 recovery 中临时更新 RAM fstab 并单独补启动配置中的服务后，runtime/VNDK APEX 正常只读挂载，程序确认 `authenticated DE key with inlinecrypt=true`、`every user's own files can be read`。用户确认“打开 data”可见文件、触摸正常。仍沿用 `16.0.0 / 2026-07-01` header，未格式化、刷写分区或重启。该验证针对无锁屏密码、可正常开机的这份移植氢 OS；有密码的氢 OS 尚未验证。

临时补启动仅供本次验证，持久修复需用更新后的 `devices/polaris.toml` 重新打包 recovery。诊断文件保存在 `target/diagnostics/polaris-hydrogen-decrypt-20261127/`。

已打包 `target/skyward-polaris-051-hydrogen-decrypt.img`，47,271,936 字节（约 45.1 MiB），SHA256：`d9aac6df00d6afa67ae8eec238c08a7d3314a13b796ce0c892c4e7c85b70984f`。与上一份内嵌 awk 镜像对照，仅 `/skyward/device.toml`、`/system/etc/skyward.fstab` 内容变化，主程序、内核、header、awk 和其他文件一致。41 项配置测试、39 项打包器测试、严格 Clippy 和容量/内容检查通过。新镜像尚未临时启动或刷写，当前验证是在原会话中的临时修复。

## v0.5.1 / 氢 OS 刷入错误 1：缺少 awk（2026-11-27）

`MIX2S_HydrogenOS_A11.zip` 的原始预检查脚本在工具检查阶段报告 `Overlay preflight: Missing recovery tool: awk`，由 `run_program` 返回 1，继而主动中止安装。该失败发生在 system/vendor/boot 写入前，不是本次日期校验或分区容量错误。原始 ZIP 与本机解压目录中的预检查脚本 SHA256 一致，未修改刷机包、检查条件或安装器。

当前底包的 Toybox 确实不包含 awk，只有增加符号链接无效。已将经过实机验证的静态 ARM64 One True Awk、原始许可证和版本记录放入 `crates/skyward-pack/assets/awk/`，由打包器通过 `include_bytes!` 内嵌。`polaris.toml` 的 `[recovery] awk = true` 自动包含该工具，无需另行编译或下载 awk。程序放到 ramdisk 的 recovery 程序同级目录，许可证和版本记录放到 `/skyward/awk-LICENSE`、`/skyward/awk-VERSION`；旧 `/sbin` 和新 `/system/bin` 布局均支持。其他机型默认关闭，未修改运行时解密代码或工作流。

正常编译打包器即可：

```bash
cd /home/skyward-diting
cargo build --locked --release -p skyward-pack
```

沿用原来的主程序、system-init、底包及字体等参数重新打包，**不再需要 `--awk target/awk`，也不依赖 `target/awk` 目录**。重新 clone 前需将本次源码、配置及 assets 内所有文件一同提交到仓库；仅重新编译主程序或只复制 TOML 到旧打包器仍然无效。可选 `--awk <目录>` 保留用于覆盖内嵌版本。`tools/build-awk.sh` 仅供维护者刷新内嵌文件时使用，具体来源、校验值及重建方法见 assets 中的 README。

本轮已在现有 recovery 的 RAM 中临时补入 awk，验证原脚本的工具检查、cache 挂载及空闲容量读取、挂载点枚举三处真实 awk 表达式，以及数值运算和失败退出码。测试未执行刷包、分区卸载或格式化。RAM 补入会在重启后消失，需要新镜像持久包含该工具。日志中的 cust 无 journal 挂载告警属于独立启动问题，非此次错误 1 的直接中止原因。

内嵌版本已生成 `target/skyward-polaris-051-awk-embedded.img`，47,271,936 字节（约 45.1 MiB），SHA256 为 `7e4ece7f6a4f79f49c3f1c3fa49691ad7b5296f8ed37c8bc6409a5b75541d75a`。已临时移走 `target/awk` 后用原命令成功打包，再与显式 `--awk target/awk` 的输出核对，ramdisk 内容完全一致。与 `awk = false` 的对照镜像相比，仅增加程序、许可证、版本记录三个文件及配置中的启用字段；内核和其余文件一致，压缩后净增加 200,704 字节（196 KiB）。沿用上次已验证的 `16.0.0 / 2026-07-01` header，本轮不自动切换其他 ROM 的密钥版本环境。

41 项配置测试、39 项打包器测试、严格 Clippy、release 构建及镜像容量和内容校验通过。AWK 程序已在当前 recovery 中独立验证，完整新镜像尚未启动或刷写，未执行氢 OS 的完整刷入；此次解决的是缺少 awk 的确定中止点，不代表其他安装步骤已经实机验证。初次工具测试位于 `target/diagnostics/polaris-awk-20261127/`，内嵌打包验证位于 `target/diagnostics/polaris-awk-embedded-20261127/`。

## v0.5.1 / Axion 2.8 有锁屏密码（2026-11-26，实机已验证）

本次尚未进入密码验证就失败：公共密钥解包先返回 Keymaster `-62`，随后仅在内存执行的 key upgrade 返回 `-38`。不能将这段日志解释为密码错误，也没有据此格式化、改写密钥或修改 Keymaster 的验证规则。

实机只读对照确认：当前 boot 头的版本字段为 `0x200001a7`（Android 16.0.0 / 2026-07），系统和 vendor 的安全补丁属性均为 `2026-07-01`；刷入的 recovery 头仍为 `0x200001a4`（2026-04），其 RAM 配置及安全服务属性也仍为 `2026-04-01`。该配置来自此前 AviumUI 的单独验证组合。合并前后 `keymaster3.rs`、`user.rs`、`keystore.rs` 和 `legacy_mount.rs` 没有差异；本次证据首先指向更换 ROM 后沿用另一 ROM 的版本头，而非已确认的 v0.5.1 密码解锁代码回归。


验证镜像：`target/skyward-polaris-051-axion28-password.img`，47,071,232 字节（约 44.9 MiB，小于 64 MiB），SHA256 为 `52aef1f25b7314bcf548bbde1b8c81597f39ca3672c729a98bc6cf18c69b6cdb`。构建、日志和镜像一致性检查记录位于 `target/diagnostics/polaris-axion-password-20261126/`，完整重建命令保存在该目录的 `build.sh`。本轮使用已更新到 v0.5.1 多语言字符集的 `target/merge-validation-20261126/MiSans-static-subset.ttf`；其他打包输入与下方已修复 4.19 底包示例相同。

经用户允许，通过 `fastboot boot` 临时启动完整镜像。运行时主程序、配置和 system-init 哈希均匹配本地输入，属性为 `16.0.0 / 2026-07-01`。日志确认 `authenticated DE key with inlinecrypt=false`，公共密钥及 DE 正常开放；用户在手机输入当前密码后，待解锁用户列表从 `[0]` 变成 `[]`，文件传输提供 `/data/media/0`。用户确认“解锁成功，文件可见”。本轮未刷写 recovery；正常解锁后 data 和共享存储按正常流程可写挂载，不改写磁盘密钥。重启仍会使用原来已刷入的旧 recovery，需要用户后续刷入验证镜像，或用更新后的 TOML 重新打包并刷入，才会持久生效。

验证：`skyward-config` 和 `skyward-crypto` 共 120 项测试通过，Android arm64/API30 关闭 Wi-Fi 的 release 构建及 release 打包器构建通过；镜像头、配置、主程序、system-init、字体及内核一致性检查通过。本轮源码提交范围仅 `devices/polaris.toml` 和本记录，不改变其他机型配置、通用源码或 GitHub Actions。

**这不是跨 ROM 通用版本头。** AviumUI 16.2.1 此前单独验证的设置是 `16.0.0 / 2026-04-01`；当前 Axion 是 `16.0.0 / 2026-07-01`。换回 AviumUI 或其他 ROM 时，应先核对该 ROM 的 boot 头及属性，再重新打包；此前 LOS 18.1 的成功记录也不能代替本次 Axion 有密码解锁验证。下方保留历史记录，其“当前配置”描述以本节为准。

## LOS 18.1 锁屏密码解锁（2026-11-25，实机已验证）

本次自动挂载已选择 `inlinecrypt=true`，公共密钥和 DE0 均通过硬件 AES-GCM 认证。原失败发生在 CE0 的 `stretching=none`：原程序只接受旧版 `nopassword`，且旧 FBE 流程不能返回“等待密码”的用户状态，输入密码的 UI/CLI 又固定使用 AIDL KeyMint。

本机 LOS 18.1 的 protector 为 v3、secdiscardable 绑定，采用 Android 11 文件式 keystore 的 `user_0/1000_USRPKEY_synthetic_password_*` 容器；CE 密钥是无 keymaster blob 的软件封装。修复读取此容器（严格校验版本、类型、标志和长度），支持 `stretching=none` 按原始派生 secret 解包；先开放 DE 并将有锁用户交给原有密码/图案界面。提交凭据后只进行一次 Gatekeeper 验证，将返回的原始认证令牌交给 Keymaster 3 打开 SP，再认证解包 CE 密钥、校验用户目录并显示内部存储。没有跳过锁屏验证、重新注册密码、改写磁盘密钥或格式化。

已有 keystore2 数据库的设备仍优先使用该数据库；只在数据库不存在时读取旧文件式 keystore，不掩盖现有数据库的读取错误。现代设备保持原来的 AIDL KeyMint 解锁路径。旧路径仍不支持 Weaver、v1/v2 SP blob 或关联用户密码；不能将本次结果泛化到这些布局。

**实机结果**：通过 `fastboot boot` 临时启动完整候选后，用户在手机输入当前凭据，确认“解锁成功，文件可见”；日志确认待解锁用户列表从 `[0]` 变成 `[]`，`/data` 和 `/sdcard` 按 `inlinecrypt` 正常可写挂载。本轮未正式刷写 recovery。原 AviumUI 和 Smartisan 单独验证镜像继续保留；当前同一 header 镜像对 LOS 18.1 的自动挂载和凭据解锁已验证，但更换 ROM 后仍需分别回归，不能宣称所有 Android 11/16 均兼容。

本次无需新增或更改 TOML 参数，沿用当前 `devices/polaris.toml` 和已修复 4.19 底包。**必须重新编译主程序并重新打包，仅复制 TOML 不能带上这次修复。** 本轮源码文件：

- `crates/skyward-crypto/src/data.rs`：旧 FBE 的 DE/CE 分阶段开放、凭据解锁及目录验证。
- `crates/skyward-crypto/src/keystore.rs`：旧 `none` 软件密钥存储及认证检查。
- `crates/skyward-crypto/src/keystore1.rs`（新增）、`lib.rs`：只读文件式 keystore 解析。
- `crates/skyward-crypto/src/keymaster3.rs`、`token.rs`：传递 Gatekeeper 认证令牌。
- `crates/skyward-crypto/src/user.rs`：复用 v3 SP 的凭据派生与双层认证解包。
- `crates/skyward/src/decrypt.rs`、`main.rs`：UI 和 CLI 统一按配置选择旧/新密钥服务。

候选镜像：`target/skyward-polaris-419-los18-password.img`，46,469,120 字节（约 44.3 MiB），SHA256：`6419cfce275272b041e7b512b6925005969a05c5c02f3700cabb66e9ea2cc11d`。打包命令见 `target/diagnostics/polaris-los18-password-20261125/pack.sh`，沿用下方底包和字体/NTFS 参数，只更换输出路径。

验证：138 项测试通过，覆盖正确/错误 secret、损坏或不支持的 keystore 容器、硬件拒绝及令牌字节序；Android arm64 精简 release 构建与含 Wi-Fi 默认功能检查通过。打包内核与既有底包一致，主程序、配置、system-init 与输入一致，镜像小于 64 MiB。日志和构建记录在 `target/diagnostics/polaris-los18-password-20261125/`；输入日志目录的 1970 日期来自设备时钟，实际本次诊断日期为 2026-11-25。

以下为前序修复的历史记录，参数和验证状态以各段日期及本节为准。


## 自动兼容候选（2026-11-25，待实机验证）

当前 polaris.toml 增加 recovery.legacy_fbe_auto = true。默认值为 false，仅本机型启用；解析器拒绝 A/B 或未启用 legacy FBE 的配置开启该功能。其他设备的默认解锁路径不变。

相同的 ice:aes-256-cts:v1 标记不能区分旧 PFK 和软件 AES 内容路径，因此不按 ROM 名称或 PRIVATE 标记硬选参数。先按配置只读挂载（ext4 仍会正常回放已提交日志），认证解包公共密钥，再读取 DE0 密钥目录并通过 Keymaster 的 AES-GCM 认证和 64 字节长度检查。只有 PRIVATE/ICE v1 的内容解析失败才允许正常卸载并切换一次 inlinecrypt，重新只读验证；遇到 I/O、密钥服务、挂载或卸载错误立即停止。成功选定后沿用该选项解锁全部用户，并进入正常可写挂载。整个过程不改写磁盘密钥。

已经被其他流程挂载的 data 不自动切换参数，避免影响 UI、MTP 或安装器。格式化后的普通文件系统仍走原有 plain-data 路径。v2 文件系统维持原 remount 路径，不能用 PRIVATE v1 的替代探测。

版本限制仍然存在：本候选保留已验证 AviumUI 的 Android 16.0.0 / 2026-04-01 镜像头及匹配属性。没有在运行时伪造另一组版本，也没有修改 Keymaster 的版本绑定。Smartisan 的旧密钥将走现有、仅在内存中的 upgrade 路径（如 HAL 要求），该组合尚未实机确认。因此当前是自动挂载兼容候选，不能宣称一份镜像已同时验证两个 ROM；之前分别验证通过的旧镜像保留不覆盖。

候选镜像 target/skyward-polaris-419-auto-fbe.img，仍使用已验证的 target/stock/polaris/recovery-419-legacyice-base.img。本轮没有改动内核、动态分区、其他机型配置或构建工作流，也没有刷写设备。后续在两套 ROM 中分别验证内部文件、触摸及重启后解锁，才能确认单镜像兼容性。

验证：132 项测试通过，Android arm64 精简版 release 构建、含 Wi-Fi 的默认功能 cargo check 和 release 打包器构建通过，git diff --check 通过。镜像 46,465,024 字节，SHA256 为 c92bb5e482bc07b7f5309fb32e616fd25bce09d16aa4f7d6eaf5ad6bc8affc90。镜像内配置、主程序和 system-init 与当前输入一致，内核与已验证底包一致。当前电脑未检测到手机，尚未临时启动或刷写本候选。

本轮文件：crates/skyward-config/src/lib.rs、crates/skyward-crypto/src/lib.rs、crates/skyward-crypto/src/data.rs、新增 crates/skyward-crypto/src/legacy_mount.rs、crates/skyward/src/decrypt.rs、devices/polaris.toml、devices/polaris-notes.md。此前 AviumUI 单配置修复的记录见下方，按当时状态保留。


## AviumUI 16.2.1 / Android 16（2026-11-25）

用户确认系统能正常启动、读取内部存储且没有锁屏密码。本次 recovery 的具体错误为 DE0 key directory 的 version 为空。公共密钥已通过 Keymaster 3 解包并安装，但 DE/CE 的 1 字节 version 被读取为异常字节（如 0x0d / 0xff）。这是文件内容未正确解密的表现，不能跳过版本检查或改写密钥文件。

已核对 AviumUI 的 vendor/etc/fstab.qcom：data 使用 ext4，未指定 inlinecrypt。此前 Polaris 配置为 Smartisan 的 4.9 PFK 数据添加了 inlinecrypt；对本次 AviumUI 数据使用它会使 DE/CE 密钥文件内容不可读。

对照结果：
- 既有已验证内核（LEGACY_PFK=y）+ inlinecrypt：DE0/version 异常，失败。
- 试验内核（LEGACY_PFK 关闭）+ inlinecrypt：DE0/version 仍异常，失败。
- 同两种内核分别去掉 inlinecrypt 后：正常 recovery data 流程成功，DE0/version 和 CE0/current/version 都是 0x31（1），所有用户文件可读。
- 因而本轮最终保留原已验证内核与工具；不需要新增内核补丁或禁用 LEGACY_PFK。试验性修改已撤回，保留诊断产物用于追溯。

当前 polaris.toml 的 data options 已移除 inlinecrypt，并匹配本机 AviumUI ZIP 的 boot header/property：Android 16.0.0 / 2026-04-01，header 为 0x200001a4。使用既有 target/stock/polaris/recovery-419-legacyice-base.img 作为 --stock，不需要更换内核。header 匹配与挂载修复同时存在，未单独验证旧 header 的兼容性。


下方 Axion 和 Smartisan 内容是各自历史组合，不能混用挂载选项与 header。未添加动态分区支持，未改动通用解密源码；本轮最终持久修改只有 devices/polaris.toml 和本记录。已有的其他源码修改属于前序任务，未被覆盖。

诊断和镜像校验记录位于 target/diagnostics/polaris-avium-20261125/。本轮通过 fastboot boot 临时启动，未刷写 recovery、格式化、改写磁盘密钥或更改分区布局。正常解密流程会按配置将 data 挂载可写。成功范围为当前无密码 AviumUI 数据；有密码、更换 ROM 和长期使用未经本轮验证。

## Axion 2.8 / Android 16（2026-11-25，候选待验证）

本次日志中的失败为 `unsupported legacy file encryption mode`。设备只读检查确认 `/data/unencrypted/mode` 是 `aes-256-xts:aes-256-cts:v2`，公共密钥 ref 为 16 字节；data 可直接挂载为 ext4，没有发现本次需要修复文件系统的证据。它与此前 Smartisan 的 PRIVATE/ICE v1 模式不同。

同时确认三处启动环境问题：

- recovery 域打开的 APEX loop 设备报 I/O error，导致安全服务准备中止。使用本底包已有 `u:r:su:s0` 域的只读 loop helper，可正常挂载同一 runtime APEX。只改变短暂辅助进程的域，不更改 SELinux 全局状态。
- Axion 的 vendor fstab 将 `cust` 用作 EROFS `system_ext`，`hwservicemanager` 则是指向 `/system/system_ext/bin/hwservicemanager` 的绝对符号链接。配置补充 `/cust` 的 EROFS 方式，并在 API36 下于 ramdisk 创建链接；系统分区保持只读。ext4 cust 的原有条目仍保留。
- 当前 recovery 头和属性仍是 Android 12 / 2022-09，而设备 boot 头实测 `0x200001a7`，即 Android 16.0.0 / 2026-07。临时补齐库和服务后 Keymaster 3 已注册，但现有密钥查询返回 `-62`，内存升级返回 `-38`。候选镜像将 header 和属性同时匹配实际 boot，结果尚待重启验证，不能将版本匹配本身视为解密成功。

本次源码修改：`skyward-crypto/src/fscrypt.rs` 根据实际 mode 区分 v1 的 8 字节描述符与 v2 的 16 字节 identifier；v2 使用内核文件系统密钥 ioctl，校验公共密钥 identifier，拒绝 Keymaster 3 不支持的 wrapped-key 模式。`data.rs` 复用已有 Keymaster 3 解包与无密码 CE 路径，使用对应政策检查；v2 解锁后保留原挂载实例并正常 remount，避免完整 umount 丢失该文件系统的密钥。v1 路径及现代 AIDL KeyMint 调用选择不变。`skyward-config/src/lib.rs` 更新说明与 Polaris 配置校验。


候选输出 `target/skyward-polaris-419-axion.img`，沿用修复后的 4.19 内核、字体、NTFS 与 system-init。生成命令与下方相同，仅将 `--out` 改为该路径。配置和加密单元测试 102 项通过，主程序 arm64 Android 构建及镜像内 header、内核、fstab、配置和程序一致性校验通过。设备实际解锁及 UI 文件列表待验证。

只读诊断和构建记录保存在 `target/diagnostics/polaris-axion-20261125/`。未刷写 recovery、未格式化、未导出或改写磁盘密钥。

## 4.19 修复结果（2026-11-24）

已在原 4.19 底包上修复并验证：SmartisanOS 8.5.3 移植版、Android 11、无锁屏密码，DE/CE 密钥可读，内部存储文件可见，触摸正常。先通过只读 `ro,noload,inlinecrypt` 检查，再按正常流程打开 data。完整配置镜像又经一次 `fastboot boot` 验证，未修改内存配置即可解锁。未刷写 recovery、格式化或更换磁盘密钥。尚未测试其他 ROM、有密码解锁、长时间运行和 ROM 刷入。

根因在 4.19 内核的 legacy ICE 路径：新 TrustZone 调用在当前固件返回 `-95`，且原配置未启用旧 PFK 的按文件派生密钥。修复需要同时使用补丁后的内核和 `inlinecrypt`，仅修改 TOML 不足以修复。

- 4.19 配置已合并到 `devices/polaris.toml`，data 默认包含 `inlinecrypt`。两份配置此前唯一的运行参数差别就是该选项；不再维护单独的 `polaris-4.19.toml`。
- 该配置不会自动判断内核。如果改回此前验证的完整 4.9 底包，需先从 `polaris.toml` 的 `/data` options 中移除 `,inlinecrypt`，再打包；切回修复后的 4.19 时重新加回。其他机型配置和通用源码没有因此修改。
- `tools/polaris-419-legacy-ice.patch` 修改内核 Kconfig、`crypto-qti-tz.c/.h` 和 `ufshcd-crypto-qti.c`。新增开关默认关闭；启用后选用旧 SCM 调用及 PFK 派生，并保留硬件密钥槽 0、1。
- `tools/polaris-419-kernel.py` 提取配置、替换 Image.gz 并保留原 ramdisk 与全部 14 份追加 DTB。只接受本次验证的底包内核哈希。
- 本次未修改 Skyward 通用解密源码。此前 AVB2 尾部解析修改属于打包修复。

可用完整镜像：`target/skyward-polaris-419-legacyice.img`，47,472,640 字节（约 45.3 MiB），SHA256：

```text
9d66d3cdb9cf1bcf00c6190a9a064e02c1829b948192cfac8497318ab03e07ea
```

该文件是无 AVB footer 的 legacy 镜像。验证采用临时启动；本次没有正式刷写它。原 `polaris/recovery.img` 没有被覆盖。

## exthm 10：使用已验证内核、启动头及免授权 ADB 重新编译

实机通过的组合使用 `target/stock/polaris/recovery-419-legacyice-base.img` 的
legacy ICE 内核，并复制 exthm 10 原 boot 的 Android 10 / 2020-08 启动头
（`target/stock/polaris/exthm10-boot.img`，SHA-256
`1fe9d5f39d73ac96c698ec70d90a5dea76a1a99a228f7542228d7f871064431a`）。
当前 `devices/polaris.toml` 已设 `preserve_stock_properties = false`，
普通 `--out` 打包会删除三项版本属性并写入免授权 root ADB 属性，无需内置主机公钥。

```bash
cd /home/skyward-diting
bash tools/build-polaris-exthm10.sh
```

脚本核对底包和启动头 SHA-256，重新编译打包器和主程序，打包时传入
`--boot-header-source`，再核对免授权 ADB 属性、原版 adbd、机型配置和
`adb_keys` 符号链接，保存到 `target/skyward-polaris-exthm10-share.img`。
脚本不会重启或刷写设备。`target/` 不是持久仓库：执行 `cargo clean` 前应备份
`target/stock/polaris/` 下这两个底包文件以及 `target/system-init/` 产物。

不要用 `--test-boot-out` / `--check` 验证 ADB：这两条路径仍保留 stock 属性
（`ro.secure=1`、`ro.adb.secure=1`、`ro.debuggable=0`），adbd 会要求主机授权。
`target/skyward-polaris.img` 的失败样本虽然有 exthm 10 配置和相同的 Skyward
主程序，但用了不同内核，也没有匹配的启动头。

## 使用本机已修复底包重新打包

已经生成的 `target/stock/polaris/recovery-419-legacyice-base.img` 包含修复内核及原始 recovery ramdisk。重新编译 Skyward 主程序后用它作为 `--stock`，配置统一使用 `devices/polaris.toml`：

以下历史命令原先验证于 Android 12 header 设置；当前配置已切换 AviumUI 的 Android 16 header。请按上方说明匹配目标 ROM，并选用不同 `--out` 保存镜像。

```bash
cd /home/skyward-diting
target/release/skyward-pack recovery \
  --stock target/stock/polaris/recovery-419-legacyice-base.img \
  --partition-size 67108864 \
  --binary target/aarch64-linux-android/release/skyward \
  --system-init target/system-init/aarch64-linux-android/release/system-init \
  --config devices/polaris.toml \
  --font target/fonts/MiSans-400-GB2312.ttf \
  --mono resources/fonts/KirkMono-Regular.ttf \
  --mono-license resources/fonts/KirkMono-OFL.txt \
  --ntfs3g target/ntfs3g \
  --out target/skyward-polaris-419-legacyice.img
```

字体和 NTFS 包延用本机已有产物；它们与本次解密修复无关。换到其他电脑时按原流程生成这些产物。只运行 Cargo 不会重建底包里的 Linux 内核。

## 在新环境重建修复内核

源码仓库：`https://github.com/polaris-avium/kernel_xiaomi_sdm845`，提交 `31d0b8099432`，与原 4.19 内核匹配。此次下载的 codeload tar.gz SHA256 为 `cb78f282ee716657ca966c013a74456164bd8d0fd93e4daf059caf09f7fb41af`。不要直接把补丁套到其他设备或其他版本内核上。

准备该提交的干净内核源码目录 `target/kernel-polaris-419`。Ubuntu 主机构建依赖包括 make、flex、bison、cpio、libelf-dev、libssl-dev、libzstd-dev、binutils-aarch64-linux-gnu、binutils-arm-linux-gnueabi。工具链使用本机 NDK r29 的 clang/LLVM。先用当前 Skyward 源码构建 `target/release/skyward-pack`，然后执行：

```bash
cd /home/skyward-diting
patch -d target/kernel-polaris-419 -p1 < tools/polaris-419-legacy-ice.patch
mkdir -p target/kernel-polaris-419-out
python3 tools/polaris-419-kernel.py extract-config \
  --stock polaris/recovery.img --out target/kernel-polaris-419-out/.config
target/kernel-polaris-419/scripts/config \
  --file target/kernel-polaris-419-out/.config \
  --enable QTI_CRYPTO_TZ_LEGACY_ICE --enable ENABLE_LEGACY_PFK \
  --set-str LOCALVERSION '-perf-skyward-legacyice' --disable LOCALVERSION_AUTO

export PATH="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin:$PATH"
make -C target/kernel-polaris-419 O="$PWD/target/kernel-polaris-419-out" \
  ARCH=arm64 CC=clang LD=ld.lld AR=llvm-ar NM=llvm-nm \
  OBJCOPY=llvm-objcopy OBJDUMP=llvm-objdump READELF=llvm-readelf STRIP=llvm-strip \
  CROSS_COMPILE=aarch64-linux-gnu- CROSS_COMPILE_ARM32=arm-linux-gnueabi- \
  LLVM_IAS=1 olddefconfig
make -C target/kernel-polaris-419 O="$PWD/target/kernel-polaris-419-out" \
  ARCH=arm64 CC=clang LD=ld.lld AR=llvm-ar NM=llvm-nm \
  OBJCOPY=llvm-objcopy OBJDUMP=llvm-objdump READELF=llvm-readelf STRIP=llvm-strip \
  CROSS_COMPILE=aarch64-linux-gnu- CROSS_COMPILE_ARM32=arm-linux-gnueabi- \
  LLVM_IAS=1 -j"$(nproc)" Image.gz

python3 tools/polaris-419-kernel.py replace \
  --stock polaris/recovery.img \
  --kernel target/kernel-polaris-419-out/arch/arm64/boot/Image.gz \
  --out target/stock/polaris/recovery-419-legacyice-base.img
```

脚本拒绝覆盖已有输出；已有本机修复底包时可直接复用，或换一个输出路径。继续使用上方完整打包命令生成 Skyward 镜像。源码、配置、补丁和脚本可同步 GitHub；boot.img、ROM、内核构建树及大型镜像不应加入源码提交。

下面保留 4.9 对照排查记录；其中的“4.19 尚待验证”描述的是修复前状态。

2026-11-24，在 SmartisanOS 8.5.3 移植版（Android 11、无锁屏密码）上，完整的旧 4.9 recovery 启动环境配合当时的 Skyward 主程序及未添加 `inlinecrypt` 的 `polaris.toml`，已成功打开内部存储。用户确认原有文件可见、触摸正常。

## 已验证的组合

- 内核：`4.9.186-perf-g10af704`。
- 底包来源：本机此前的 `target/diagnostics/polaris-no-fastbootd-20261122/skyward-polaris-fastbootd-enabled.img`。
- 保留该底包的内核、启动头、init 脚本、SELinux 策略和动态库。
- 更新 `system/bin/recovery` 和 `skyward/device.toml` 为当前版本。`skyward/system-init` 经比较与当前版本相同。
- DE0、CE0/current 的密钥布局版本均读为 `1`，`/data/media/0` 可用。
- 主程序 SHA256：`2109e6effaf1b32686b56882dd8bd6b2026a430c01fd4334c4a24d8ced641773`。

验证镜像为 `target/diagnostics/polaris-smartisan-20261124/skyward-polaris-complete-49.img`，大小 66,908,160 字节（约 63.8 MiB，小于 64 MiB）。SHA256：

```text
f758d588f1b3267b8821a7f60b1a4a8027deb51cab734b20a0c801434fb79f6f
```

本轮通过 `fastboot boot` 临时启动验证，未刷写 recovery、未格式化或更换磁盘密钥。Skyward 成功解锁后会按正常流程将 data 挂载为可写。测试范围是启动、解密、文件列表及触摸；未验证长时间运行或 ROM 刷入。

## 修复前 4.19 底包的问题（历史记录）

本机 `polaris/recovery.img` 是新的 4.19 底包，并未在本轮替换为 4.9。其内核为 `4.19.325-cip130-st14-perf-g31d0b8099432`，镜像 SHA256：

```text
009f65b889843267a55dda9c61781c47612af5e16b3433edcca3d18999fbc2f5
```

相同 Skyward 主程序及配置使用该底包时，公共密钥目录可读，但 legacy ICE 加密目录中的文件内容异常。`layout Q` 是异常内容的表现，不能作为新的有效密钥布局来接受。只读添加 `inlinecrypt` 后，内核报 UFS/ICE 密钥槽编程失败 `-95`，并出现 I/O 错误。软件回退诊断也没有获得正确明文。

原版 4.19 recovery 可以启动，但它是类原生 recovery，本次未获得其解密能力的有效对照结果。仅将旧 4.9 内核放入 4.19 的启动环境也未成功进入 Skyward。因此当前证据支持使用完整的已验证 4.9 底包；4.19 内核、固件与启动环境的具体兼容修复仍待验证，不能宣称是 TOML 已解决的问题。

## 修复前的 4.9 备用方案（历史记录）

当前 `polaris/recovery.img` 仍是 4.19，继续以它作为 `--stock` 输入会保留本次失败的底包组合。只更新本配置不会改变内核或启动环境。应使用能解密该 ROM 的完整 4.9 底包重新打包，或使用上述已验证镜像。

本轮没有为此修改解密源码；`polaris.toml` 仅增加适用底包的说明。此前 `skyward-bootimg` 的 AVB2 尾部解析修改解决的是 4.19 镜像的打包报错，与 ICE 解密失败分属不同问题。

本机完整诊断结果和对照镜像构建脚本位于 `target/diagnostics/polaris-smartisan-20261124/`。这些是本地诊断产物，不应将 ROM、密钥或大型镜像提交到源码仓库。
## ROM 安装触发 modem 重启的防护（2026-12-26）

来自 `C:\Program Files\UotanToolbox\Bin\platform-tools\logs\20261226-135053\` 的设备/Recovery/kernel/pstore 日志表明，`AviumUI-16.2.1-polaris-20260501-Unofficial-Vanilla.zip`（1,677,413,043 字节，设备名 polaris 校验通过）被 Skyward 识别为带 install-script 的 ZIP。安装开始后约 1.8 秒，pstore 记录 modem subsystem restart、ICNSS firmware down 和 WLAN firmware hang；设备后续仍留在 Recovery。该目录没有 `install-script.log`，所以 updater 脚本最终退出码及具体失败行未被采集，不把此证据误报为 ROM 脚本错误。

polaris 的 QCOM WLAN/modem runtime 在 Wi-Fi 开启期间必须维持 remote-storage 与 RFS backing。旧安装路径会在开始写分区前关闭供电客户端并停止 modem 依赖服务；本机日志观察到这条 teardown 路径紧邻 subsystem restart。因此 polaris 配置现改为 Recovery 启动时默认 Wi-Fi 关闭；已启动的 modem/WLAN 栈不再在 ROM install 期间尝试强行关闭，而是安全拒绝开始并提示重启 Recovery、保持 Wi-Fi 关闭。没有 qcom_remote_storage 配置的机型逻辑不变。

构建命令：`ANDROID_NDK_HOME=/home/ndk29/android-ndk-r29 CARGO_BUILD_JOBS=2 cargo ndk -t arm64-v8a --platform 30 build --locked --release -p skyward`，随后以 `polaris/recovery-axion-base.img` 为底包和 polaris 64 MiB 分区参数打包。`target/skyward-polaris-install-wifi-guard.img` 大小 50,479,104 字节；SHA-256 `ac6b74dc4199e65abcc8107d3ef28a830764944070d408b6736380dd7d70c660`。Packer 预检通过。镜像尚未在手机上启动或执行 ROM 安装验证。

## AviumUI 16.2.1：使用原生 4.19 底包恢复 Keymaster 注册

本次故障镜像 `target/skyward-polaris.img` 实际包含 Axion 的内核和 2026-07 启动镜像头。它在 Skyward 中读取已安装 AviumUI 的 2026-04 系统属性，两个值来自不同位置。临时诊断镜像中 QSEE listener 已就绪，但 Keymaster 3 的 `configure` 返回 TA 状态 `-38` 后退出。当前对照同时换回了 Avium 原版内核和镜像头，尚未单独验证哪个差异触发了拒绝。

以本机 AviumUI 原版 `polaris/recovery1.img` 打包。离线验证产物的内核与该 Recovery 及 AviumUI `polaris/boot.img` 逐字节相同，镜像头保留原始 Android 16.0.0 / 2026-04。`polaris/boot.img` 只用于核对，打包不需要 Axion 文件，也不需要单独提供 Avium 的 boot。实机 `fastboot boot` 后，Recovery ADB 正常，Keymaster 3 和 Gatekeeper 默认服务均已注册。随后用户在 Skyward 界面确认可看到原有内部存储文件；ADB 核对 `/data` 和 `/sdcard` 已挂载，文件传输指向 `/data/media/0`。解锁后的日志为 `target/polaris-avium-hal-log-diag/native-april-current/recovery-unlock.log`。本轮仅临时启动，没有刷写分区。

在 `/home/skyward-diting` 已生成主程序和 system-init 后，复现本次临时镜像：

```bash
./target/release/skyward-pack recovery \
  --stock polaris/recovery1.img \
  --partition-size 67108864 \
  --binary target/aarch64-linux-android/release/skyward \
  --system-init target/system-init/aarch64-linux-android/release/system-init \
  --config devices/polaris.toml \
  --font target/diagnostics/polaris-avium-20261222/MiSansVF.ttf \
  --mono target/diagnostics/polaris-avium-20261222/KirkMono-Regular.ttf \
  --mono-license target/diagnostics/polaris-avium-20261222/KirkMono-OFL.txt \
  --adb-key /mnt/c/Users/Administrator/.android/adbkey.pub \
  --test-boot-out target/skyward-polaris-avium16-202604-native-authorized-testboot.img
```

`--adb-key` 使用当前电脑的 ADB 公钥；换电脑时用对应的公钥路径。产物 50,520,064 字节，SHA-256 `7b9ad81dd9519a48bd7cf25cb38d1e22c697a7636f0c02eaafeef27e53532e5b`。实机日志位于 `target/polaris-avium-hal-log-diag/native-april-current/recovery.log`。


## Axion 2.8 复测（2026-12-26）

用户确认手机已刷入 Axion 并进入 fastboot。本次通过 `fastboot boot` 临时启动此前已验证的 Axion 原生内核 + Avium ramdisk 镜像，未写 recovery 分区。设备回报 `product: polaris`；镜像 SHA-256 与 12 月 24 日记录相同（`a644ca7e88d3f295fd844a849ceaee855e8112a463e7dddc91789144e95483fa`）。Recovery 识别系统补丁为 2026-07-01，Keymaster 3 与 Gatekeeper 均注册；自动解密日志显示待解锁用户 `[]`，文件传输指向 `/data/media/0`。启动记录保存在 `target/diagnostics/polaris-axion-kernel-avium-ramdisk-control/recheck-20261226-155915/recovery-startup.log`。用户侧原有文件可见性仍待本轮确认。


同日按用户要求换回当天通过 AviumUI 验证的原生 `recovery1.img` 打包镜像 `target/skyward-polaris-avium16-202604-native-authorized-testboot.img`（SHA-256 `7b9ad81dd9519a48bd7cf25cb38d1e22c697a7636f0c02eaafeef27e53532e5b`），仅临时启动于当前 Axion。首页与 ADB 正常，日志确认 Keymaster 3 与 Gatekeeper 均注册，但打开 data 时，Keymaster 3 拒绝公共密钥的内存升级请求（`-38`），`/data` 没有挂载，未到锁屏凭据验证阶段。已安装系统报告 2026-07-01，Recovery 的只读属性拒绝更新；这是一项观测，不能单凭它或该错误码确定根因。日志：`target/diagnostics/polaris-avium-20261226/test-on-axion/recovery.log`。未刷写分区。


## 三 ROM 解密兼容性基线

目标是在同一台 MIX 2S 上，使用同一个 SHA-256 的 Skyward 镜像，让 MIUI、AviumUI 和 Axion 各自通过原有密钥服务及用户凭据打开原有文件。下表是目前可复现的独立对照，不代表已有通用镜像。

| 已安装 ROM | 当前通过实机验证的 4.19 组合 | 文件和验证范围 |
| --- | --- | --- |
| MIUI `V12.5.1.0.QDGCNXM` | legacy ICE 4.19 + MIUI 原厂 ramdisk，镜像头 Android 10 / 2020-12 | `target/diagnostics/polaris-miui125-stock/skyward-polaris-miui125-stock-ramdisk-419-test.img`，SHA-256 `f45ade70634405e734456a076a2df6575bc15b41526d63af48fce3e8f7dc1470`；日志显示 `/data` 已挂载、锁定用户为空。 |
| AviumUI 16.2.1 静态版 | `polaris/recovery1.img` 的原生 4.19 内核和 ramdisk，镜像头 Android 16 / 2026-04 | `target/skyward-polaris-avium16-202604-native-authorized-testboot.img`，SHA-256 `7b9ad81dd9519a48bd7cf25cb38d1e22c697a7636f0c02eaafeef27e53532e5b`；用户已确认原有文件可见。 |
| Axion 2.8 静态版，增量 `1786340364` | Axion 原生 4.19 + Avium ramdisk，镜像头 Android 16 / 2026-07 | `target/diagnostics/polaris-axion-kernel-avium-ramdisk-control/skyward-polaris-axion-native-version-tempboot.img`，SHA-256 `a644ca7e88d3f295fd844a849ceaee855e8112a463e7dddc91789144e95483fa`；历史有密码解锁通过，本次复测自动打开 `/data`。 |

三份测试镜像的 SHA-256 已重新核对。关键反例是把第二行的同一文件临时启动在 Axion 上：两项 HAL 均注册，公共密钥的 `upgradeKey` 返回 `-38`，`/data` 未挂载。`[[service_profile]]` 可选择启动哪些进程以及如何启动，不能改变镜像内核或启动镜像头；当前尚无证据表明仅切换服务配置能修好这组公共密钥错误。MIUI 的 4.19 测试日志还显示使用 `inlinecrypt`，AviumUI 成功日志则选择 `inlinecrypt=false`。这是 HAL 已能处理密钥后的另一层兼容性。

单镜像验收：三套 ROM 均先验证 Android 可正常读原有文件，再用完全相同的候选 `fastboot boot`。记录服务注册、公共密钥认证、使用设备原有锁屏凭据后的用户解锁及界面文件可见性。保留 ROM 的正常 Keymaster 版本绑定和认证行为。每项失败单独记录；服务注册单独通过不计为解密成功。


### Axion：Keymaster 3 GCM 升级参数对照

对照 Android 16 AOSP `vold`、Keystore2 和 Keymaster 3 HIDL 定义后，检查到 Skyward 的 `upgradeKey` 参数没有传入同一解密操作的 GCM nonce。用保持 2026-04 原版 Avium 启动头的已验证镜像重新组装，只替换 Skyward 主程序；离线核对内核、启动头与其余 617 个 ramdisk 条目均保持一致。候选 `target/skyward-polaris-avium16-native-keymaster-nonce-control.img` SHA-256 `e1c433ab79bfea3b3cae9cf9d6518243f145233677df821aa107309eae30917c`；Keymaster 3 的 7 项本地测试通过。

在同一台运行 Axion 2.8 的 MIX 2S 上临时启动：ADB 正常，Keymaster 3 和 Gatekeeper 注册；补充 nonce 后，升级公共密钥仍返回 `-38`，`/data` 没有挂载。这排除了单独补齐 nonce 能解决当前问题的假设，并不能凭此确定 TA 拒绝的原因。已撤回本轮实验性源码改动，保留候选镜像与 `target/diagnostics/polaris-avium-20261226/test-on-axion/aosp-interop/nonce-control-recovery.log`。未刷写分区、格式化或改动锁屏凭据。


### Avium ramdisk + legacy ICE：Axion 手动打开 data 对照

`target/skyward-polaris-v061-avium-legacyice-dualrom-test.img`，SHA-256 `710b1148ff133bab82f01a8469a70e72659c3e909fb5c1b268bfdae7ced3aab1`。与 AviumUI 原生内核验证版相比，只替换为 legacy ICE 4.19 内核；ramdisk 逐字节一致，保留 Android 16 / 2026-04 原始启动版本信息。

当前 Axion 2.8 实机临时启动成功，ADB 正常，Keymaster 3 与 Gatekeeper 注册。手动点“打开 data”后，公共 FBE 密钥的 `upgradeKey` 多次返回 `-38`，未挂载 `/data`，也未到锁屏验证。此处与 Avium 原生内核在 Axion 上的失败阶段一致，说明单换 legacy ICE 不能修复。候选与已验证的 Axion 原生组合还存在内核、版本信息及 Skyward 可执行文件差异，未将错误归因于某一项。当前候选未在 AviumUI 上实机解密，不算已兼容双 ROM。未刷写、格式化或修改 SELinux。

采集：`target/skyward-polaris-v061-avium-legacyice-dualrom-test.axion-unlock.txt`，镜像及实机结果清单：`target/skyward-polaris-v061-avium-legacyice-dualrom-test.verification.json`。


### Axion：逐项比对与仅替换 Skyward 主程序的对照

逐项比较当前失败的 legacy ICE 镜像（`710b1148ff133bab…`）和已验证的 Axion 原生组合（`a644ca7e88d3f295…`）：618 个 ramdisk 条目路径及所核对的权限等元数据一致，4 个文件的内容不同。`skyward/device.toml` 解析后完全相同；其余差异为字体、`prop.default` 的补丁属性和 `system/bin/recovery` 主程序。内核和启动头版本信息也不同。两轮日志均显示同路径的 QSEE 监听器、Keymaster 3、Gatekeeper 正常注册，失败镜像随后在公共 FBE 密钥 `upgradeKey` 阶段返回 `-38`；仅凭注册日志不能判断成功版是否发起了同一请求。历史上 4 月/7 月的 legacy ICE 对照复核只差启动头版本字段一个字节，但旧对照失败于服务 `configure`，不能直接作为当前请求阶段的修复。

保持已验证 Axion 原生内核、原有版本信息及安全设置，只替换为当前失败镜像的 Skyward 主程序，生成 `target/diagnostics/polaris-axion-program-only-control/skyward-polaris-axion-native-current-program-control.img`（SHA-256 `d25c5ff8c3751e66c0272a064e8c3ed7721737613c0e55c220c063818cfae7cf`）。打包后重新读图核对了未变的内核、启动头和另外 617 个 ramdisk 条目。这份镜像仅用于定位 Skyward 程序差异，尚未临时启动。完整镜像对照：`target/skyward-polaris-v061-avium-legacyice-dualrom-test.axion-full-compare.json`。

该主程序对照已在同一台 Axion 2.8 上经 `fastboot boot` 临时启动。实机核对 Skyward 主程序 SHA-256 与失败镜像相同，SELinux 为 Enforcing；原版 Axion 环境下 Keymaster 3、Gatekeeper 注册，`/data` 自动挂载，Skyward 已提供 `/data/media/0`，未见先前的 `upgradeKey -38`。这说明更换主程序本身不足以复现失败，未在此轮拆分内核与真实启动版本信息的影响。用户已在 Skyward 确认原有文件可见。日志：`target/diagnostics/polaris-axion-program-only-control/axion-runtime.txt`。


### Avium / Axion：公开 4.19 驱动对象对照

公开的 `31d0b8099432` 和 `68473250d525` 同仓分叉。18 个 QSEECom、SCM、QTEE、UFS/ICE 及 fscrypt 相关路径的 Git 文件对象一致；没有找到可直接移植的 QSEECom 改动。Axion `-dirty` 成品的未提交差异仍未知。实测两套打包环境的内核与版本信息均不同，日志未证明成功版也调用 `upgradeKey`。记录：`target/diagnostics/polaris-kernel-source-comparison/result.md`。

### 2026-12-26：同一 Skyward 诊断程序的 Keymaster 3 阶段对照

在同一台安装 Axion 2.8 的 MIX 2S 上，用 `fastboot boot` 临时启动两份诊断镜像；两份用同一 Skyward 主程序，分别保留各自底包的内核和启动版本信息。均从界面触发「打开 data」。

| 诊断底包 | 第一次 GCM `begin` | `upgradeKey` | 实机结果 |
| --- | --- | --- | --- |
| Axion 原生 4.19 + Avium ramdisk | 观测到 5 次操作直接成功 | 未调用 | 对应 5 次 `update/finish` 成功，`/data` 已打开 |
| Avium legacy ICE 4.19 | `-62`，请求升级密钥 | `-38` | 设备级 FBE 密钥解包失败，未进入锁屏凭据验证，未挂载 `/data` |

失败版中 Keymaster 3 与 Gatekeeper 均完成注册。对照确立了两套启动环境从 `begin` 开始的行为差异；两份镜像的内核与启动版本信息仍不同，不能据此确定具体根因。`-38` 未指明被拒的输入，同一主程序在 Axion 原生底包上成功也不代表 `upgradeKey` 已验证。日志位于 `target/diagnostics/polaris-keymaster-stage-trace/`，未刷写或格式化。

### 2026-12-26：Avium legacy ICE 的独立 Keymaster 3 测试密钥

在仍安装 Axion 2.8 的同一台 MIX 2S 上临时启动 `skyward-polaris-avium-legacyice-keymaster-fixture.img`（SHA-256 `fdabb7f478bf7efc2927bd935fc90b6751cfa8200786794353cb27bd8e8d7061`）。与 Avium 阶段对照镜像相比仅替换 Skyward 主程序；已核对内核、启动版本字段及其他 617 个 ramdisk 条目一致，实机二进制 SHA-256 与诊断构建一致，SELinux 仍为 Enforcing。

| 测试 | 结果 |
| --- | --- |
| 导入新随机 AES 测试密钥并通过 Skyward 执行已知明文的 GCM 解密 | 成功 |
| 用相同的 4 个 FBE 参数向 Keymaster 3 显式发送 `upgradeKey` | 返回 `0` 和替换 blob |
| 用替换 blob 重新执行 GCM，校验得到的明文 | 成功 |

这验证了当前 HAL 能处理这类请求，排除了整个 `upgradeKey` 通道不可用或这组参数对所有密钥均不受理的解释。测试密钥是在当前 Avium recovery 环境中新建的，不代表 Axion 已有 FBE 密钥的跨环境升级通过；不能据此确定 `-38` 的具体根因。测试没有读取现有 FBE 密钥或安装系统的凭据数据库，没有导出测试 key blob 或碰触锁屏凭据；`/data` 在测试完成时未挂载。未刷写或格式化。探针：`crates/skyward-crypto/examples/keymaster3-upgrade-fixture.rs`。实机日志：`target/diagnostics/polaris-keymaster-stage-trace/avium-live-synthetic-fixture.log`。单测 95 项通过。
