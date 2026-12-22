#!/bin/bash
# Full tokio-on-z/OS validation: build test on LoP, collect GOFF,
# transfer, link, run. Usage: bash tokiotest_run.sh
set -e
PORT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "${PORT_DIR}/zopen-lop-lib"

# 1. build on LoP
${LOP_SSH} "${LOP_HOST}" bash <<'EOF'
set -e
cd /tmp/tokiotest
rm -rf target
export RUSTC=/gsa/rtpgsa-p11/09/rustcross/v186/lop/rustcross/260610/usr/local/bin/rustc
~/.rustup/toolchains/1.86.0-powerpc64le-unknown-linux-gnu/bin/cargo build --release --target s390x-ibm-zos > /tmp/tokio_build.log 2>&1 || true
grep -cE "^error" /tmp/tokio_build.log || true
T=/tmp/tokiotest/target/s390x-ibm-zos/release
SYSROOT=$($RUSTC --print sysroot)
AR=/gsa/rtpgsa-p11/09/rustcross/v186/lop/llvm/bin/llvm-ar
LLC=/gsa/rtpgsa-p11/09/rustcross/v186/lop/llvm/bin/llc
D=/tmp/tokio_collect
rm -rf $D && mkdir -p $D/objflat
i=0
for lib in $(find $T -name "*.rlib") $SYSROOT/lib/rustlib/s390x-ibm-zos/lib/*.rlib; do
  case "$lib" in *.old) continue;; esac
  d=$D/x$i; mkdir -p $d
  (cd $d && $AR x "$lib" 2>/dev/null || true)
  i=$((i+1))
done
cp $(find $T -name "*.rcgu.o") $D/objflat/ 2>/dev/null || true
for pd in $D/x*; do
  for f in $pd/*.o; do
    [ -f "$f" ] || continue
    m=$(xxd -p -l 2 "$f")
    if [ "$m" = "4243" ]; then
      $LLC -mtriple=s390x-ibm-zos -filetype=obj -relocation-model=pic -o $D/objflat/$(basename $pd)_$(basename $f) "$f"
    elif [ "$m" = "03f0" ]; then
      cp "$f" $D/objflat/$(basename $pd)_$(basename $f)
    fi
  done
done
rm -rf $D/x*
echo "collected $(ls $D/objflat/*.o | wc -l) objects"
tar czf /tmp/tokio_objects.tar.gz -C $D/objflat .
EOF

# 2. transfer + link + run on z/OS
lop_get_file /tmp/tokio_objects.tar.gz /tmp/tokio_objects.tar.gz
cd /tmp/tokiolink
python3 -c "import gzip; f=gzip.open('/tmp/tokio_objects.tar.gz'); open('/tmp/tokio_objects.tar','wb').write(f.read())"
rm -rf obj && mkdir obj
/home/haritha/zopen_23may/zopen/usr/local/altbin/tar xf /tmp/tokio_objects.tar -C obj
chtag -r obj/*.o 2>/dev/null

CLANG=/home/haritha/install_test/usr/lpp/IBM/oelcpp/v3r0/bin
ZOSLIB=/home/haritha/zopen_23may/zopen/usr/local/zopen/zoslib/zoslib-v4.0.5.20260618_120743.zos
SUP="${PORT_DIR}/lop-support"
$CLANG/clang++ -mzos-target=zosv2r5 -march=z13 -fzos-le-char-mode=ascii \
  -o tokiotest obj/*.o rust_alloc_shims.o \
  -Wl,-x,"$SUP/libunwind.x" -L"$ZOSLIB/lib" -lzoslib \
  "$SUP/zos_shims.o" "$SUP/user_shims.o" "$SUP/mlock_shims.o"
echo "=== RUNNING TOKIO TEST ON z/OS ==="
LIBPATH="$ZOSLIB/lib" ./tokiotest
echo "exit=$?"
