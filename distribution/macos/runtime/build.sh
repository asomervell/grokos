#!/bin/bash
set -euo pipefail
recipe="$(cd "$(dirname "$0")" && pwd)"
if [ -f "$recipe/../sources/qemu-11.1.4.tar.xz" ]; then
    default_root="$(cd "$recipe/.." && pwd)"
else
    repository="$(cd "$recipe/../../.." && pwd)"
    default_root="$repository/target/grokos-runtime"
fi
root="${GROKOS_RUNTIME_BUILD:-$default_root}"
mkdir -p "$root"
root="$(cd "$root" && pwd)"
cd "$root"
if [ "$(du -sk "$root" | awk '{print $1}')" -gt 2097152 ]; then
    echo "Runtime build cache exceeds 2 GiB; remove disposable build products before continuing." >&2
    exit 1
fi
python="${PYTHON:-python3}"
"$python" -m venv "$root/tools"
"$root/tools/bin/python" -m pip install meson==1.12.1 ninja==1.13.2 pycotap==1.3.1
"$root/tools/bin/python" "$recipe/fetch.py" "$root/sources"
export PATH="$root/tools/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=13.0
export CFLAGS="-Os -mmacosx-version-min=13.0 -ffile-prefix-map=$root=/grokos-build -fdebug-prefix-map=$root=/grokos-build"
export CXXFLAGS="$CFLAGS"
export OBJCFLAGS="$CFLAGS"
export CC=clang
export CXX=clang++
export OBJC=clang
export LDFLAGS='-mmacosx-version-min=13.0'
export PKG_CONFIG_PATH="$root/prefix/lib/pkgconfig"
prefix="$root/prefix"
mkdir -p deps-build "$prefix"
cmake -S sources/pcre2-10.49 -B deps-build/pcre2 -G Ninja -DCMAKE_INSTALL_PREFIX="$prefix" -DCMAKE_OSX_DEPLOYMENT_TARGET=13.0 -DCMAKE_BUILD_TYPE=MinSizeRel -DBUILD_SHARED_LIBS=OFF -DPCRE2_BUILD_PCRE2GREP=OFF -DPCRE2_BUILD_TESTS=OFF -DPCRE2_SUPPORT_JIT=OFF -DPCRE2_BUILD_PCRE2_16=OFF -DPCRE2_BUILD_PCRE2_32=OFF
cmake --build deps-build/pcre2 -j 8
cmake --install deps-build/pcre2
mkdir -p sources/glib-2.90.2/subprojects/packagecache
cp sources/proxy-libintl-0.5.tar.gz sources/glib-2.90.2/subprojects/packagecache/
meson setup --reconfigure deps-build/glib sources/glib-2.90.2 --prefix "$prefix" --default-library static --buildtype minsize -Dnls=disabled -Dtests=false -Dintrospection=disabled -Ddocumentation=false -Dman-pages=disabled -Dsysprof=disabled -Dlibmount=disabled -Dselinux=disabled -Dglib_debug=disabled -Dcharsetalias_dir=/grokos-runtime/lib -Dlocaledir=/grokos-runtime/share/locale
ninja -C deps-build/glib -j 8
meson install -C deps-build/glib --no-rebuild
meson setup --reconfigure deps-build/pixman sources/pixman-0.46.4 --prefix "$prefix" --default-library static --buildtype minsize -Dtests=disabled -Ddemos=disabled -Dlibpng=disabled -Dgtk=disabled
ninja -C deps-build/pixman -j 8
meson install -C deps-build/pixman --no-rebuild
meson setup --reconfigure deps-build/slirp sources/libslirp-v4.9.7 --prefix "$prefix" --default-library static --buildtype minsize
ninja -C deps-build/slirp -j 8
meson install -C deps-build/slirp --no-rebuild
meson setup --reconfigure deps-build/dtc sources/dtc-1.8.1 --prefix "$prefix" --default-library static --buildtype minsize -Dtools=false -Dtests=false -Dpython=disabled -Dyaml=disabled -Dvalgrind=disabled
ninja -C deps-build/dtc -j 8
meson install -C deps-build/dtc --no-rebuild

cp "$recipe/devices.mak" "$root/sources/qemu-11.1.4/configs/devices/aarch64-softmmu/grokos.mak"
if ! grep -q '@"GrokOS' "$root/sources/qemu-11.1.4/ui/cocoa.m"; then
    patch -d "$root/sources/qemu-11.1.4" -p1 < "$recipe/cocoa-title.patch"
fi
cp "$recipe/retina-window-size.h" "$root/sources/qemu-11.1.4/ui/retina-window-size.h"
if ! grep -q 'retina-window-size.h' "$root/sources/qemu-11.1.4/ui/cocoa.m"; then
    patch -d "$root/sources/qemu-11.1.4" -p1 < "$recipe/cocoa-retina.patch"
fi
mkdir -p "$root/build"
cd "$root/build"
export PKG_CONFIG="$recipe/pkg-config-static.py"
export PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig"
export GROKOS_STATIC_LIB_PATH="$prefix/lib"
../sources/qemu-11.1.4/configure \
 --prefix=/grokos-runtime --target-list=aarch64-softmmu \
 --with-devices-aarch64=grokos --without-default-features --without-default-devices \
 --enable-hvf --enable-cocoa --enable-slirp --enable-pixman --enable-fdt=system \
 --disable-tcg --disable-debug-info --disable-tools --disable-docs \
 --disable-guest-agent --disable-modules --disable-rust --disable-plugins \
 --disable-install-blobs --audio-drv-list= \
 --extra-cflags="$CFLAGS -ffunction-sections -fdata-sections -I$prefix/include" \
 --extra-ldflags="$LDFLAGS -Wl,-dead_strip -L$prefix/lib" \
 --python="$root/tools/bin/python"
ninja -j 8 qemu-system-aarch64
strip -x qemu-system-aarch64
codesign --force --sign - --entitlements ../sources/qemu-11.1.4/accel/hvf/entitlements.plist qemu-system-aarch64
"$root/tools/bin/python" "$recipe/package-sources.py" "$root"
