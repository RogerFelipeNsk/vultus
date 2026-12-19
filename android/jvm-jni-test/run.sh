#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
AAR="$ROOT/android/vultus-sdk/build/outputs/aar/vultus-sdk-release.aar"

if [ ! -f "$AAR" ]; then
  echo "erro: AAR não encontrado em $AAR (rode cargo xtask android antes)" >&2
  exit 1
fi

JAVA_BIN="java"
if [ -n "${JAVA_HOME:-}" ] && [ -x "$JAVA_HOME/bin/java" ]; then
  JAVA_BIN="$JAVA_HOME/bin/java"
fi

KOTLINC_BIN="${KOTLINC_BIN:-$(command -v kotlinc || true)}"
if [ -z "$KOTLINC_BIN" ]; then
  echo "erro: kotlinc não encontrado no PATH" >&2
  exit 1
fi

KOTLINC_REAL="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$KOTLINC_BIN")"
KOTLIN_HOME="$(cd "$(dirname "$KOTLINC_REAL")/.." && pwd)"
STDLIB_JAR=""
for candidate in \
  "$KOTLIN_HOME/libexec/lib/kotlin-stdlib.jar" \
  "$KOTLIN_HOME/lib/kotlin-stdlib.jar"
do
  if [ -f "$candidate" ]; then
    STDLIB_JAR="$candidate"
    break
  fi
done
if [ -z "$STDLIB_JAR" ]; then
  STDLIB_JAR="$(find "$HOME/.gradle/caches" -name 'kotlin-stdlib-2.1.20.jar' 2>/dev/null | head -n 1 || true)"
fi
if [ -z "$STDLIB_JAR" ] || [ ! -f "$STDLIB_JAR" ]; then
  echo "erro: kotlin-stdlib.jar não encontrado" >&2
  exit 1
fi

cargo build --manifest-path "$ROOT/Cargo.toml" -p vultus-ffi --release

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

unzip -p "$AAR" classes.jar > "$TMP_DIR/classes.jar"
"$KOTLINC_BIN" \
  -cp "$TMP_DIR/classes.jar:$STDLIB_JAR" \
  "$ROOT/android/jvm-jni-test/VultusJniHostTest.kt" \
  -d "$TMP_DIR/test-classes"

"$KOTLINC_BIN" \
  -cp "$TMP_DIR/classes.jar:$STDLIB_JAR" \
  "$ROOT/android/demo/src/main/kotlin/com/vultus/demo/PreviewGeometry.kt" \
  "$ROOT/android/demo/src/main/kotlin/com/vultus/demo/SessionMetricsCollector.kt" \
  "$ROOT/android/demo/src/main/kotlin/com/vultus/demo/ModelVerifier.kt" \
  "$ROOT/android/demo/src/main/kotlin/com/vultus/demo/VultusFrameAdapter.kt" \
  "$ROOT/android/demo/src/main/kotlin/com/vultus/demo/CaptureSessionController.kt" \
  "$ROOT/android/jvm-jni-test/DemoAdapterJniTest.kt" \
  -d "$TMP_DIR/demo-adapter-classes"

"$KOTLINC_BIN" \
  -cp "$TMP_DIR/classes.jar:$STDLIB_JAR" \
  "$ROOT/android/demo/src/main/kotlin/com/vultus/demo/PreviewGeometry.kt" \
  "$ROOT/android/demo/src/main/kotlin/com/vultus/demo/SessionMetricsCollector.kt" \
  "$ROOT/android/demo/src/main/kotlin/com/vultus/demo/ModelVerifier.kt" \
  "$ROOT/android/demo/src/main/kotlin/com/vultus/demo/VultusFrameAdapter.kt" \
  "$ROOT/android/demo/src/main/kotlin/com/vultus/demo/CaptureSessionController.kt" \
  "$ROOT/android/demo/src/main/kotlin/com/vultus/demo/autocapture/FramingHeuristic.kt" \
  "$ROOT/android/demo/src/main/kotlin/com/vultus/demo/autocapture/AutoCaptureCoordinator.kt" \
  "$ROOT/android/jvm-jni-test/AutoCaptureJniTest.kt" \
  -d "$TMP_DIR/auto-capture-classes"

(
  cd "$ROOT"
  "$JAVA_BIN" \
    -Djava.library.path="$ROOT/target/release" \
    -cp "$TMP_DIR/test-classes:$TMP_DIR/classes.jar:$STDLIB_JAR" \
    VultusJniHostTestKt
  "$JAVA_BIN" \
    -Djava.library.path="$ROOT/target/release" \
    -cp "$TMP_DIR/demo-adapter-classes:$TMP_DIR/classes.jar:$STDLIB_JAR" \
    DemoAdapterJniTestKt
  "$JAVA_BIN" \
    -Djava.library.path="$ROOT/target/release" \
    -cp "$TMP_DIR/auto-capture-classes:$TMP_DIR/classes.jar:$STDLIB_JAR" \
    AutoCaptureJniTestKt
)
