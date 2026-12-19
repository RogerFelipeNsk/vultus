#!/usr/bin/env bash
# Host JVM/JNI proof of the T18 persistent template repository. Needs: an AAR built by
# `cargo xtask android` (classes only are used), kotlinc, a JDK, and builds the Rust library with the
# test-only `android-storage-harness` feature into a SEPARATE target dir (never the AAR's).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
AAR="$ROOT/android/vultus-sdk/build/outputs/aar/vultus-sdk-release.aar"
[ -f "$AAR" ] || { echo "erro: AAR não encontrado em $AAR (rode cargo xtask android)" >&2; exit 1; }

JAVA_BIN="java"
[ -n "${JAVA_HOME:-}" ] && [ -x "$JAVA_HOME/bin/java" ] && JAVA_BIN="$JAVA_HOME/bin/java"
KOTLINC_BIN="${KOTLINC_BIN:-$(command -v kotlinc || true)}"
[ -n "$KOTLINC_BIN" ] || { echo "erro: kotlinc não encontrado" >&2; exit 1; }
KOTLINC_REAL="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$KOTLINC_BIN")"
KOTLIN_HOME="$(cd "$(dirname "$KOTLINC_REAL")/.." && pwd)"
STDLIB_JAR=""
for c in "$KOTLIN_HOME/libexec/lib/kotlin-stdlib.jar" "$KOTLIN_HOME/lib/kotlin-stdlib.jar"; do
  [ -f "$c" ] && STDLIB_JAR="$c" && break
done
[ -n "$STDLIB_JAR" ] || STDLIB_JAR="$(find "$HOME/.gradle/caches" -name 'kotlin-stdlib-2.1.20.jar' 2>/dev/null | head -n 1 || true)"
[ -f "$STDLIB_JAR" ] || { echo "erro: kotlin-stdlib.jar não encontrado" >&2; exit 1; }

HARNESS_TARGET="${VULTUS_HARNESS_TARGET_DIR:-$ROOT/target/storage-harness}"
CARGO_TARGET_DIR="$HARNESS_TARGET" cargo build --manifest-path "$ROOT/Cargo.toml" -p vultus-ffi \
  --release --features android-storage-harness --offline --locked

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT
unzip -p "$AAR" classes.jar > "$TMP_DIR/classes.jar"

"$KOTLINC_BIN" -nowarn \
  -cp "$TMP_DIR/classes.jar:$STDLIB_JAR" \
  "$ROOT/android/storage-test/src/main/kotlin/com/vultus/storagetest/Harness.kt" \
  "$ROOT/android/jvm-jni-test/JceKeyProvider.kt" \
  "$ROOT/android/jvm-jni-test/NioFileOps.kt" \
  "$ROOT/android/jvm-jni-test/VaultJniHostTest.kt" \
  -d "$TMP_DIR/test-classes"

run_java() {
  "$JAVA_BIN" \
    -Djava.library.path="$HARNESS_TARGET/release" \
    "$@" \
    -cp "$TMP_DIR/test-classes:$TMP_DIR/classes.jar:$STDLIB_JAR" \
    VaultJniHostTestKt
}

if [ "${1:-}" = "--prove-worker-failure" ]; then
  # R2 proof: a simulated exception inside a stress worker MUST fail the host test.
  if run_java -Dvultus.inject.workerFailure=true > "$TMP_DIR/inject.log" 2>&1; then
    echo "erro: a exceção simulada de worker NÃO reprovou a prova" >&2
    exit 1
  fi
  grep -F "worker falhou: IllegalStateException" "$TMP_DIR/inject.log" | head -n 2
  echo "ok: exceção simulada de worker reprovou a prova"
  exit 0
fi

run_java
