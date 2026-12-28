# Bundled NTFS-3G for Android

This is the same static ARM64 reader produced by `tools/build-ntfs3g.sh`
with Android NDK r29, targeting API 30. The pinned upstream NTFS-3G revision
is `7f0f841fc52cf719106c5c93bafe465004e36816` from `tuxera/ntfs-3g`.

- `ntfs-3g`: SHA-256 `51b1c2d8f247501df0466883837f866e394f766b45a3e5e23e849f21e80c204f`.
- `COPYING`: upstream licence, shipped with the reader.
- `source.tar.gz`: the corresponding source, including the checksum-pinned
  upstream archive, Android patch and build script. The packer embeds all
  three files when NTFS-3G is selected.

To rebuild off-line after installing the Android NDK and the host dependencies
listed in the build script, extract `source.tar.gz` and run:

```sh
cd corresponding-source
ANDROID_NDK_HOME=/path/to/ndk bash tools/build-ntfs3g.sh /path/to/output
```

Replace the three files together when updating the embedded reader. Rebuild
`skyward-pack` to pick up the new assets.
