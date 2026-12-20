#!/usr/bin/env bash
# Cross-compile in the Linux container. Only /out persists between builds.
set -euo pipefail
target=x86_64-w64-mingw32
prefix=$PWD/deps
jobs=$(nproc)
export PKG_CONFIG_LIBDIR=$prefix/lib/pkgconfig
mkdir -p /out/sources "$prefix/include"
archives=()
while read -r sha archive url; do
    path=/out/sources/$archive
    if [[ ! -f "$path" ]]; then
        curl -fsSL --retry 3 "$url" -o "$path.part"
        echo "$sha  $path.part" | sha256sum -c -
        mv "$path.part" "$path"
    else
        echo "$sha  $path" | sha256sum -c -
    fi
    archives+=("$archive")
    dir=${archive%%.*}
    mkdir -p "$dir"
    tar -xf "$path" --strip-components=1 -C "$dir"
done < /scripts/sources.lock

make -C nv PREFIX="$prefix" install
cp -r amf-headers/AMF "$prefix/include/"
(
    cd zlib
    CHOST=$target ./configure --static --prefix="$prefix"
    make -j"$jobs" libz.a
    make install
)
(
    cd lame
    CFLAGS="-O2" ./configure --host="$target" --prefix="$prefix" --disable-shared \
        --disable-frontend --disable-decoder --disable-gtktest
    make -j"$jobs"
    make install
)
(
    cd x264
    ./configure --host="$target" --cross-prefix="$target-" --prefix="$prefix" \
        --enable-static --disable-cli --disable-opencl --bit-depth=8 --chroma-format=420
    make -j"$jobs"
    make install
)
cmake -S vpl -B vpl-build -DCMAKE_SYSTEM_NAME=Windows \
    -DCMAKE_C_COMPILER=$target-gcc -DCMAKE_CXX_COMPILER=$target-g++ \
    -DCMAKE_RC_COMPILER=$target-windres -DCMAKE_INSTALL_PREFIX="$prefix" \
    -DBUILD_SHARED_LIBS=OFF -DBUILD_EXAMPLES=OFF -DINSTALL_EXAMPLES=OFF
cmake --build vpl-build -j "$jobs"
cmake --install vpl-build
# libvpl's MinGW .pc omits the C++ runtime needed by the static dispatcher.
sed -i 's/^Libs.private:.*/& -lstdc++ -lwinpthread/' "$PKG_CONFIG_LIBDIR/vpl.pc"

cd ffmpeg
./configure --enable-cross-compile --target-os=mingw32 --arch=x86_64 \
    --cross-prefix="$target-" --pkg-config=pkg-config --pkg-config-flags=--static \
    --extra-cflags="-I$prefix/include" --extra-ldflags="-L$prefix/lib -static" \
    --disable-autodetect --disable-everything --disable-network --disable-doc \
    --disable-debug --disable-ffplay --enable-small --enable-gpl --enable-version3 \
    --enable-zlib --enable-libx264 --enable-libmp3lame \
    --enable-ffnvcodec --enable-nvenc --enable-amf --enable-libvpl --enable-d3d11va \
    --enable-protocol=file,pipe --enable-indev=lavfi \
    --enable-demuxer=rawvideo,pcm_s16le,mov,wav,mp3,flac,image2,image_png_pipe \
    --enable-muxer=mp4,null,image2,mp3,wav,flac,pcm_s16le,pcm_f32le,rawvideo \
    --enable-encoder=libx264,h264_nvenc,h264_amf,h264_qsv,png,aac,libmp3lame,pcm_s16le,flac,pcm_f32le,rawvideo \
    --enable-decoder=rawvideo,wrapped_avframe,pcm_s16le,aac,flac,mp3float,png,h264 \
    --enable-parser=h264,aac,mpegaudio,flac,png \
    --enable-filter=pad,scale,format,aresample,amix,alimiter,color
make -j"$jobs" ffmpeg.exe ffprobe.exe
mkdir -p /out/bin
for exe in ffmpeg.exe ffprobe.exe; do
    "$target-strip" -s "$exe" -o "/out/bin/$exe"
    "$target-objdump" -p "/out/bin/$exe" | grep 'DLL Name'
done
{
    cat COPYING.GPLv3
    for notice in ../x264/COPYING ../lame/{LICENSE,COPYING} ../vpl/LICENSE ../zlib/LICENSE; do
        printf '\n--- %s ---\n' "$notice"
        cat "$notice"
    done
    head -n 31 ../amf-headers/AMF/core/Version.h
    head -n 26 ../nv/include/ffnvcodec/nvEncodeAPI.h
} > /out/LICENSE
{
    echo '轻录屏专用 FFmpeg 9.1 (Windows x64) — GPL v3 or later'
    echo '源码及构建脚本见同版本 Release 附件 ffmpeg-sources.tar。'
    echo 'https://github.com/fengfengzhidao/qingluping/releases'
    echo '解包源码后，在解包目录使用 Linux Docker 运行以下命令：'
    echo 'docker build -t qingluping-ffmpeg .'
    echo 'docker run --rm -v "$PWD:/out" qingluping-ffmpeg'
    cat /scripts/sources.lock
} > /out/README.txt
tar -cf /out/ffmpeg-sources.tar -C /scripts Dockerfile build.sh sources.lock .dockerignore \
    -C /out "${archives[@]/#/sources/}"
