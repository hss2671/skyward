# Xiaomi Mi Note 3 (jason) WLAN overlay

This overlay is opt in. It was developed for the SDM660 4.19 recovery kernel and the Android 11 vendor image present on the test device. Keep `wlan.ko` and the recovery kernel from the same kernel build. Other ROMs may use different vendor libraries or firmware paths.

Build the local tools with `bash tools/build-jason-wlan-tools.sh <archive-directory>`. The input archives are the QRTR v1.0 release of `linux-msm/qrtr`, the Debian `wpa_2.11.orig.tar.xz` source tarball, and the OpenWrt `libnl-tiny` source archive. Name them `qrtr-source.tar.gz`, `hostap-source.tar.gz`, and `libnl-source.tar.gz`, respectively. The script checks their SHA-256 hashes before extraction. The standalone supplicant supports open and WPA2-PSK networks; WPA3-SAE and enterprise EAP are outside this build.

Run `bash tools/build-jason-wlan.sh <output.img>` after building the tools. To produce a local fastboot-only test image with ADB authentication enabled, set `JASON_TEST_ADB_KEY` to your computer's `adbkey.pub` file. The packer validates the helper executables as static AArch64 programs. Keep the applicable upstream notices and source materials with any distributed helper build.

For repeated builds, use `skyward-pack jason-wlan-base --stock <original-base.img> --kernel-payload <matching-Image.gz-dtb> --tools <helper-directory> --modules <prepared-module-directory> --out <wlan-base.img>` once. Keep the WLAN configuration with `vendor_boot` in `modules.sources`. Then pass the prepared image as `--stock` to `skyward-pack recovery` and omit `--jason-wlan-tools` and `--ramdisk-modules`. The prepared image is a build input; build the final recovery before using it on the device. Recreate the base when the kernel and its module change.

For a compact base, supply `--compact-module <wlan.ko.lzma>` instead of `--modules` to `jason-wlan-base`. Use the compact configuration and small font for the final image. To reproduce the temporary image, use `--test-boot-out`; for a regular output with the same default properties, set `recovery.preserve_stock_properties = true` in the compact configuration.

The modem remote storage runs on private zram copies. Skyward will request a fresh recovery session before ROM installation once the modem stack is active. Keep Wi-Fi off in that session before starting an install.

Current validation: the recovery sees the hardware keys and processes injected Menu, Back, and Home events. The modem and WLAN firmware started with QRTR and created `wlan0`; the standalone supplicant responded to its control socket. Reliable scanning, association and wireless file transfer still need device verification.
