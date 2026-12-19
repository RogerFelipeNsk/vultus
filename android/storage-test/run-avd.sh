#!/usr/bin/env bash
# T18: proves the Android template vault on the already-running AVD with the REAL AndroidKeyStore.
#
# Installs ONLY the isolated package com.vultus.storagetest (never replaces a package: plain
# `adb install`, no -r), runs three instrumentation phases separated by real process termination
# of that package, scans the logcat of that package's UID only, and cleans up: test keys of both
# purposes, test files and the package itself. It never touches com.vultus.demo, other apps, the
# camera or the AVD state.
#
# Success (exit 0) is printed only AFTER the cleanup is PROVEN: the cleanup instrumentation
# reported `cleanup=done` and `result=PASS`, the uninstall reported `Success`, and a package query
# that itself worked (it lists `package:android`) shows the package gone while the demo state is
# unchanged. A failed or unproven cleanup, or a failed `pm` query, is a non-zero exit.
#
# Test seams (no device needed): VULTUS_ADB (adb replacement), VULTUS_SKIP_BUILD=1 with VULTUS_APK.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
ADB_BIN="${VULTUS_ADB:-adb}"
SERIAL="${VULTUS_AVD_SERIAL:-emulator-5554}"
EXPECT_AVD="${VULTUS_AVD_NAME:-Vultus_API_35}"
EXPECT_ABI="arm64-v8a"
PKG="com.vultus.storagetest"
DEMO_PKG="com.vultus.demo"
INSTR="$PKG/.StorageInstrumentation"
AAR="$ROOT/android/vultus-sdk/build/outputs/aar/vultus-sdk-release.aar"
STAGE="$ROOT/target/storage-test"
SDK="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
SCOPE="vultus-t18-test-$(date +%s)-$RANDOM"
INJECT_ARG=""
[ "${VULTUS_INJECT_WORKER_FAILURE:-0}" = 1 ] && INJECT_ARG="-e inject_worker_failure true"
INSTALLED_BY_RUN=0
FAILED=0
WORKER_FAILURE=0
CLEANUP_DONE=0
CLEANUP_PROVEN=0
DEMO_BEFORE=""

adb_() { command "$ADB_BIN" -s "$SERIAL" "$@"; }

# Lists installed packages. Fails (non-zero) if the query itself failed or looks unreliable: a
# working `pm list packages` always lists `package:android`. An error is never "package absent".
pm_packages() {
  local out
  out="$(adb_ shell pm list packages 2>&1 | tr -d '\r')" || return 1
  printf '%s\n' "$out" | grep -qx "package:android" || return 1
  printf '%s\n' "$out"
}

# 0 = present, 1 = absent, 2 = unknown (query failed).
package_state() {
  local pkg="$1" list
  list="$(pm_packages)" || return 2
  if printf '%s\n' "$list" | grep -Fxq "package:$pkg"; then return 0; fi
  return 1
}

# Confirms target, ABI and absence of the test package. Aborts (exit 2) on any doubt.
preflight() {
  adb_ get-state >/dev/null || { echo "erro: adb get-state falhou" >&2; exit 2; }
  local avd abi rc=0
  avd="$(adb_ emu avd name | head -n 1 | tr -d '\r')"
  abi="$(adb_ shell getprop ro.product.cpu.abi | tr -d '\r')"
  echo "serial=$SERIAL avd=$avd abi=$abi api=$(adb_ shell getprop ro.build.version.sdk | tr -d '\r')"
  [ "$avd" = "$EXPECT_AVD" ] || { echo "erro: AVD '$avd' != '$EXPECT_AVD'" >&2; exit 2; }
  [ "$abi" = "$EXPECT_ABI" ] || { echo "erro: ABI '$abi' != '$EXPECT_ABI'" >&2; exit 2; }
  package_state "$PKG" || rc=$?
  case "$rc" in
    1) ;;
    0) echo "erro: $PKG já instalado; não será substituído" >&2; exit 2 ;;
    *) echo "erro: consulta de pacotes (pm) falhou; ausência de $PKG não confirmada" >&2; exit 2 ;;
  esac
}

demo_state() { # prints present|absent|unknown
  local rc=0
  package_state "$DEMO_PKG" || rc=$?
  case "$rc" in 0) echo present ;; 1) echo absent ;; *) echo unknown ;; esac
}

# Runs the cleanup once; sets CLEANUP_PROVEN=1 only when everything is proven. Never aborts early:
# every step runs so as much as possible is cleaned even if one step fails.
run_cleanup() {
  [ "$CLEANUP_DONE" = 1 ] && return 0
  CLEANUP_DONE=1
  echo "== Limpeza"
  [ "$INSTALLED_BY_RUN" = 1 ] || { CLEANUP_PROVEN=1; echo "nenhuma instalação confirmada nesta execução"; return 0; }
  local proven=1 out rc=0

  package_state "$PKG" || rc=$?
  if [ "$rc" = 0 ]; then
    out="$(adb_ shell am instrument -w -e phase cleanup -e scope "$SCOPE" "$INSTR" 2>&1 | tr -d '\r' || true)"
    printf '%s\n' "$out" | grep -E "result=|cleanup=|INSTRUMENTATION_CODE" || true
    if printf '%s\n' "$out" | grep -q "cleanup=done" && printf '%s\n' "$out" | grep -q "result=PASS"; then
      echo "limpeza de chaves e arquivos de teste comprovada (cleanup=done, result=PASS)"
    else
      echo "ALERTA: limpeza de chaves e arquivos não comprovada" >&2; proven=0
    fi
    adb_ shell am force-stop "$PKG" >/dev/null 2>&1 || true
    out="$(adb_ uninstall "$PKG" 2>&1 | tr -d '\r' || true)"
    echo "uninstall: $out"
    printf '%s\n' "$out" | grep -qx "Success" || { echo "ALERTA: desinstalação não reportou Success" >&2; proven=0; }
  elif [ "$rc" = 1 ]; then
    echo "ALERTA: pacote ausente antes de comprovar a limpeza" >&2; proven=0
  else
    echo "ALERTA: consulta pm falhou; não é possível provar a limpeza" >&2; proven=0
  fi

  rc=0; package_state "$PKG" || rc=$?
  case "$rc" in
    1) echo "pacote $PKG removido (confirmado por consulta pm válida)" ;;
    0) echo "ALERTA: $PKG ainda instalado" >&2; proven=0 ;;
    *) echo "ALERTA: consulta pm final falhou; remoção não comprovada" >&2; proven=0 ;;
  esac

  if [ -n "$DEMO_BEFORE" ] && [ "$(demo_state)" != "$DEMO_BEFORE" ]; then
    echo "ALERTA: estado de $DEMO_PKG mudou (antes=$DEMO_BEFORE)" >&2; proven=0
  fi
  echo "pacotes com.vultus* depois: $(adb_ shell pm list packages com.vultus 2>/dev/null | tr -d '\r' | tr '\n' ' ')"
  rm -rf "$STAGE/gradle-build" 2>/dev/null || true
  CLEANUP_PROVEN=$proven
  [ "$proven" = 1 ]
}

# Abnormal exits (set -e, signals) also clean up, and an unproven cleanup is never a success.
on_exit() {
  local rc=$?
  run_cleanup || rc=1
  [ "$CLEANUP_PROVEN" = 1 ] || rc=1
  exit "$rc"
}
trap on_exit EXIT

echo "== Pré-checagem do AVD (somente leitura)"
preflight
DEMO_BEFORE="$(demo_state)"
echo "pacotes com.vultus* antes: $(adb_ shell pm list packages com.vultus | tr -d '\r' | tr '\n' ' ')"

if [ "${VULTUS_SKIP_BUILD:-0}" = 1 ]; then
  APK="${VULTUS_APK:?VULTUS_APK obrigatório com VULTUS_SKIP_BUILD=1}"
else
  echo "== Build (harness em diretório separado; o AAR não é alterado)"
  [ -f "$AAR" ] || { echo "erro: AAR ausente (rode cargo xtask android)" >&2; exit 1; }
  NDK="${ANDROID_NDK_HOME:-$(ls -d "$SDK"/ndk/* | sort | tail -n 1)}"
  BIN="$(ls -d "$NDK"/toolchains/llvm/prebuilt/*/bin | head -n 1)"
  CC_PATH="$BIN/aarch64-linux-android24-clang"
  CC_aarch64_linux_android="$CC_PATH" AR_aarch64_linux_android="$BIN/llvm-ar" \
  CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_PATH" \
  CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384" \
  CARGO_TARGET_DIR="$STAGE/cargo" \
    cargo build --manifest-path "$ROOT/Cargo.toml" -p vultus-ffi --release \
      --target aarch64-linux-android --features android-storage-harness --offline --locked
  mkdir -p "$STAGE/jniLibs/arm64-v8a" "$STAGE/libs"
  cp "$STAGE/cargo/aarch64-linux-android/release/libvultus_ffi.so" "$STAGE/jniLibs/arm64-v8a/libvultus_ffi.so"
  unzip -p "$AAR" classes.jar > "$STAGE/libs/vultus-sdk-classes.jar"
  ( cd "$ROOT/android" && gradle :storage-test:assembleDebug --offline --no-daemon -q )
  APK="$(ls "$STAGE"/gradle-build/outputs/apk/debug/*.apk | head -n 1)"
fi
echo "apk=$APK"

START_TS="$(adb_ shell "date '+%m-%d %H:%M:%S.000'" | tr -d '\r')"
echo "== Reconfirmação imediatamente antes da instalação"
preflight
echo "== Instalação isolada (sem substituir)"
# A failed install can mean another process just installed the package.
# Never uninstall or instrument a package we cannot claim.
install_result="$(adb_ install -t "$APK" | tr -d '\r')" || { echo "instalação não confirmada" >&2; exit 1; }
grep -Fxq Success <<< "$install_result" || { echo "instalação não confirmada" >&2; exit 1; }
INSTALLED_BY_RUN=1
echo "Success"

run_phase() {
  local phase="$1" out
  echo "== Fase $phase"
  # shellcheck disable=SC2086
  out="$(adb_ shell am instrument -w -e phase "$phase" -e scope "$SCOPE" ${INJECT_ARG:-} "$INSTR" 2>&1 | tr -d '\r' || true)"
  printf '%s\n' "$out" | grep -E "result=|checks=|key_inside|INSTRUMENTATION_CODE|Process crashed|FAIL" || true
  if [ "$phase" = 1 ] && [ -n "$INJECT_ARG" ] && grep -Fq "result=FAIL: worker falhou: IllegalStateException" <<< "$out"; then
    WORKER_FAILURE=1
    return 1
  fi
  printf '%s\n' "$out" | grep -q "result=PASS" || { echo "FALHA na fase $phase" >&2; printf '%s\n' "$out" | tail -n 15 >&2; FAILED=1; return 1; }
}

kill_process() {
  adb_ shell am force-stop "$PKG" || return 1
  sleep 2
  if [ -n "$(adb_ shell pidof "$PKG" | tr -d '\r')" ]; then
    echo "erro: processo $PKG ainda ativo" >&2; FAILED=1; return 1
  fi
  echo "processo $PKG encerrado (pidof vazio)"
}

if run_phase 1; then
  kill_process && run_phase 2 && kill_process && run_phase 3 || FAILED=1
elif [ "$WORKER_FAILURE" != 1 ]; then
  FAILED=1
fi

echo "== Varredura de logcat (desde $START_TS)"
TEST_UID="$(adb_ shell pm list packages -U "$PKG" | tr -d '\r' | awk -v p="package:$PKG" '$1 == p && $2 ~ /^uid:[0-9]+$/ {print substr($2, 5)}')"
[[ "$TEST_UID" =~ ^[0-9]+$ ]] || { echo "erro: UID do pacote de teste não confirmado" >&2; exit 1; }
LOGS="$(adb_ logcat -d --uid="$TEST_UID" -T "$START_TS" | tr -d '\r')"
echo "linhas de logcat analisadas: $(printf '%s\n' "$LOGS" | wc -l | tr -d ' ')"
if printf '%s\n' "$LOGS" | grep -E "subject-[a-z]|VLTT|SENSITIVE_TEST" >/dev/null; then
  echo "FALHA: logcat contém identificador ou conteúdo sensível sintético" >&2; FAILED=1
else
  echo "logcat sem identificadores, VLTT ou marcadores sensíveis"
fi

# Success is declared only after the cleanup is proven.
run_cleanup || FAILED=1
[ "$CLEANUP_PROVEN" = 1 ] || FAILED=1
if [ "${VULTUS_INJECT_WORKER_FAILURE:-0}" = 1 ]; then
  # Proof that a simulated worker exception fails the instrumentation: failure is the expectation.
  if [ "$WORKER_FAILURE" = 1 ] && [ "$FAILED" = 0 ] && [ "$CLEANUP_PROVEN" = 1 ]; then
    echo "storage-test AVD: exceção simulada de worker reprovou a prova, limpeza comprovada"; FAILED=0; exit 0
  fi
  echo "storage-test AVD: a injeção de falha NÃO reprovou a prova ou a limpeza falhou" >&2; exit 1
fi
if [ "$FAILED" = 0 ]; then echo "storage-test AVD: OK"; else echo "storage-test AVD: FALHOU" >&2; exit 1; fi
