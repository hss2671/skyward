# SPDX-License-Identifier: GPL-3.0-or-later
# Recovery adapter, sourced after KernelSU's installer function definitions.
export BOOTMODE=false KSU=true ASH_STANDALONE=1
export KSU_HAS_HOT_INSTALL=false
OUTFD=1
MODPATH=
TMPDIR=$SKYWARD_TMP
NVBASE=$SKYWARD_ADB
POSTFSDATAD=$NVBASE/post-fs-data.d
SERVICED=$NVBASE/service.d
ui_print() { printf '%s\n' "$*"; }
recovery_actions() { :; }
recovery_cleanup() { :; }
ensure_bb() { :; }
setup_flashable() { :; }
# Views are bound only in the child's private mount namespace. Keep recovery's
# own executables and libraries in /system; expose Android read-only by directory.
mount_partitions() {
  SYSTEM_ROOT=false
  case "$SKYWARD_SYSTEM" in */system/system|/system_root/system) SYSTEM_ROOT=true ;; esac
  SLOT=$(getprop ro.boot.slot_suffix)
  [ -n "$SKYWARD_SYSTEM" ] || abort '! Installed Android system is not mounted'
  for name in app priv-app framework etc usr xbin; do
    [ "$SKYWARD_SYSTEM" != /system ] || break
    [ -d "$SKYWARD_SYSTEM/$name" ] || continue
    mkdir -p "/system/$name" || abort '! Cannot prepare Android system view'
    mount -o bind "$SKYWARD_SYSTEM/$name" "/system/$name" || abort '! Cannot bind Android system view'
  done
  if [ "$SKYWARD_SYSTEM" != /system ] && [ -f "$SKYWARD_SYSTEM/build.prop" ]; then
    [ -f /system/build.prop ] || touch /system/build.prop || abort '! Cannot prepare build.prop'
    mount -o bind "$SKYWARD_SYSTEM/build.prop" /system/build.prop || abort '! Cannot expose build.prop'
  fi
  for name in product system_ext mi_product; do
    [ -d "/mnt/$name" ] || continue
    target="/$name"
    [ ! -L "$target" ] || target=$(readlink -f "$target")
    [ -n "$target" ] || abort '! Cannot resolve Android partition view'
    mkdir -p "$target" || abort '! Cannot prepare Android partition view'
    mount -o bind "/mnt/$name" "$target" || abort '! Cannot bind Android partition view'
  done
}
# Read the installed ROM, not recovery's own SDK (which may differ).
api_level_arch_detect() {
  API=$(grep_prop ro.build.version.sdk "$SKYWARD_SYSTEM/build.prop")
  [ -n "$API" ] || API=$(grep_prop ro.system.build.version.sdk "$SKYWARD_SYSTEM/build.prop")
  ABI=$(grep_prop ro.product.cpu.abi "$SKYWARD_SYSTEM/build.prop")
  [ -n "$ABI" ] || ABI=$(grep_prop ro.system.product.cpu.abilist "$SKYWARD_SYSTEM/build.prop" | cut -d, -f1)
  case "$ABI" in
    arm64-v8a) ARCH=arm64; ABI32=armeabi-v7a; IS64BIT=true ;;
    armeabi*) ARCH=arm; ABI32=armeabi-v7a; IS64BIT=false ;;
    x86_64) ARCH=x64; ABI32=x86; IS64BIT=true ;;
    x86) ARCH=x86; ABI32=x86; IS64BIT=false ;;
    *) abort '! Cannot determine installed Android architecture' ;;
  esac
  case "$API" in ''|*[!0-9]*) abort '! Cannot determine installed Android API' ;; esac
  export API ARCH ABI ABI32 IS64BIT
}
# Both traditional magic mount and overlay mount understand these markers.
mark_replace() {
  mkdir -p "$1" && touch "$1/.replace" || abort '! Cannot mark replacement directory'
  setfattr -n trusted.overlay.opaque -v y "$1" 2>/dev/null || :
}
install_module
[ -f "$SKYWARD_MODULE_ROOT/$SKYWARD_MODULE_ID/module.prop" ] || exit 1
exit 0
