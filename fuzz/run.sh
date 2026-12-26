#!/bin/sh
# Fuzz every target at once: fuzz/run.sh [seconds, default 60]. Needs cargo-fuzz.
# No AddressSanitizer: distro Rust often lacks it, and our own code has no unsafe.
# libFuzzer needs sanitizer flags, which stable Rust allows with RUSTC_BOOTSTRAP.
cd "$(dirname "$0")/.." || exit 1
export RUSTC_BOOTSTRAP=1
secs=${1:-60}
targets=$(cargo fuzz list)
cargo fuzz build -s none >fuzz/build.log 2>&1 || { tail -5 fuzz/build.log; exit 1; }
pids=
for t in $targets; do
  mkdir -p "fuzz/corpus/$t"
  cargo fuzz run -s none "$t" "fuzz/corpus/$t" "fuzz/seeds/$t" -- -max_total_time="$secs" -timeout=5 \
    -rss_limit_mb=2048 -max_len=16384 -print_final_stats=1 >"fuzz/target/$t.log" 2>&1 &
  pids="$pids $t:$!"
done
bad=0
for p in $pids; do
  t=${p%%:*}
  if wait "${p##*:}"; then r=PASS; else r=FAIL; bad=1; fi
  runs=$(sed -n 's/^stat::number_of_executed_units: *//p' "fuzz/target/$t.log")
  cov=$(grep -o 'cov: [0-9]*' "fuzz/target/$t.log" | tail -1)
  echo "$r fuzz $t: ${runs:-?} inputs, ${cov:-no coverage}"
done
[ $bad = 0 ] || grep -hE "panicked|ERROR|SUMMARY|assert" fuzz/target/*.log | head -20
exit $bad
