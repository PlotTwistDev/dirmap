#!/bin/bash
# Usage: run.sh <worktree> <label> [test filter / args...]
# Runs the crate's tests with a unique scratch HOME/TMPDIR/XDG dirs, one thread.
set -u
W=$1; L=$2; shift 2
SCR=/home/user/scratch-run/$L-$(date -u +%Y%m%dT%H%M%SZ)-$$
mkdir -p $SCR/home $SCR/tmp $SCR/xdg-data $SCR/xdg-config $SCR/xdg-cache
[ -n "${VRUNAS:-}" ] && chown -R $VRUNAS $SCR
LOG=/home/user/scratch-logs/$L.log
cd $W
C=$(git rev-parse HEAD); D=$(git status --porcelain | wc -l)
BIN=$(cargo test --no-run --message-format=json 2>/dev/null | python3 -c 'import sys,json
for l in sys.stdin:
  m=json.loads(l)
  if m.get("reason")=="compiler-artifact" and m.get("profile",{}).get("test") and m.get("executable") and m["target"]["kind"]==["bin"]: print(m["executable"])' | head -1)
[ -z "$BIN" ] && { echo "build failed" > $LOG; exit 2; }
export LD_LIBRARY_PATH=$(dirname $(find $CARGO_TARGET_DIR/debug -name "libggml-base.so*" -print -quit))
echo "commit=$C dirty=$D bin_sha256=$(sha256sum $BIN | cut -c1-64) scratch=$SCR user=${VRUNAS:-root} args=$* tmpdir=${VTMP:-$SCR/tmp}" > $LOG
${VRUNAS:+runuser -u $VRUNAS --} env LD_LIBRARY_PATH=$LD_LIBRARY_PATH HOME=$SCR/home TMPDIR=${VTMP:-$SCR/tmp} XDG_DATA_HOME=$SCR/xdg-data XDG_CONFIG_HOME=$SCR/xdg-config XDG_CACHE_HOME=$SCR/xdg-cache ${DIRMAP_XVOL:+DIRMAP_XVOL=$DIRMAP_XVOL} \
  $BIN --test-threads=1 "$@" >> $LOG 2>&1
rc=$?; echo "exit=$rc" >> $LOG; exit $rc
