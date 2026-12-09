#!/usr/bin/env bash
# Automated regression tests for fsc-rs rectangle capture (step 2).
# Runs without any GUI interaction: unit tests + headless freeze/crop
# + pixel-consistency + PNG validity. Exit code 0 = all pass.
set -u
cd "$(dirname "$0")/.."

PASS=0
FAIL=0

run_test() {
    local name="$1"; shift
    if "$@" > /tmp/fsc-test-out.log 2>&1; then
        echo "PASS: $name"
        PASS=$((PASS+1))
    else
        echo "FAIL: $name"
        echo "  ---- output ----"
        sed 's/^/  /' /tmp/fsc-test-out.log | head -20
        FAIL=$((FAIL+1))
    fi
}

echo "=== fsc-rs rectangle-capture regression tests ==="

# 1. Unit tests (config codec + freeze + crop_rect).
run_test "cargo test" cargo test --quiet

# 2. Config round-trip still intact.
run_test "config round-trip" cargo run --quiet -- --verify

# 3. Headless freeze + crop + PNG.
OUT="C:/Users/VerNe/AppData/Local/Temp/fsc-rs-regression.png"
rm -f "$OUT"
run_test "headless capture" cargo run --quiet -- --capture-test "$OUT"

# 4. PNG file exists and has a valid signature + IHDR.
run_test "png validity" node -e "
const fs=require('fs');
const buf=fs.readFileSync('$OUT');
const sig=[0x89,0x50,0x4e,0x47,0x0d,0x0a,0x1a,0x0a];
for(let i=0;i<8;i++){if(buf[i]!==sig[i])throw new Error('bad signature');}
const w=buf.readUInt32BE(16), h=buf.readUInt32BE(20);
if(w<1||h<1)throw new Error('bad IHDR');
console.log('png', w+'x'+h, 'ok');
"

# 5. Pixel consistency: two freezes agree on static content.
run_test "pixel consistency" cargo run --quiet -- --pixel-consistency

echo ""
echo "=== $PASS passed, $FAIL failed ==="
[ "$FAIL" -eq 0 ]