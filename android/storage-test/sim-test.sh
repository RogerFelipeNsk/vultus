#!/usr/bin/env bash
# R3 proof without a device: runs run-avd.sh against fake-adb.sh in several failure modes and
# checks that success is declared only after a PROVEN cleanup and that every unproven or failed
# cleanup, `pm` query failure or unsafe target gives a non-zero exit. No emulator is touched.
set -uo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
APK="$(mktemp)"
fails=0
trap 'rm -f "$APK"' EXIT

run_case() { # name mode expected_rc must_match(regex) must_not_match(regex) [extra env...]
  local name="$1" mode="$2" want="$3" must="$4" mustnot="$5"
  local dir out rc
  dir="$(mktemp -d)"
  out="$(FAKE_DIR="$dir" FAKE_MODE="$mode" VULTUS_ADB="$HERE/fake-adb.sh" VULTUS_SKIP_BUILD=1 VULTUS_APK="$APK" \
        "$HERE/run-avd.sh" 2>&1)"; rc=$?
  local ok=1
  if [ "$want" = zero ] && [ "$rc" -ne 0 ]; then ok=0; fi
  if [ "$want" = nonzero ] && [ "$rc" -eq 0 ]; then ok=0; fi
  printf '%s\n' "$out" | grep -Eq "$must" || ok=0
  if [ -n "$mustnot" ] && printf '%s\n' "$out" | grep -Eq "$mustnot"; then ok=0; fi
  if [ "$ok" = 1 ]; then echo "PASS  $name (rc=$rc)"; else echo "FAIL  $name (rc=$rc)"; printf '%s\n' "$out" | tail -n 12; fails=$((fails+1)); fi
  CASE_DIR="$dir"
}

run_case "sucesso só depois da limpeza comprovada" ok zero "storage-test AVD: OK" "ALERTA|FALHOU"
# OK must be printed after the cleanup proof.
out="$(FAKE_DIR="$(mktemp -d)" FAKE_MODE=ok VULTUS_ADB="$HERE/fake-adb.sh" VULTUS_SKIP_BUILD=1 VULTUS_APK="$APK" "$HERE/run-avd.sh" 2>&1)"
if [ "$(printf '%s\n' "$out" | grep -n "removido (confirmado" | head -1 | cut -d: -f1)" -lt "$(printf '%s\n' "$out" | grep -n "storage-test AVD: OK" | head -1 | cut -d: -f1)" ]; then
  echo "PASS  OK impresso depois da prova de remoção"; else echo "FAIL  ordem de OK"; fails=$((fails+1)); fi

run_case "consulta pm falha na pré-checagem (não é 'ausente')" pm_fail_initial nonzero "consulta de pacotes \(pm\) falhou" "Instalação isolada|storage-test AVD: OK"
grep -q "^adb .*install" "$CASE_DIR/calls.log" && { echo "FAIL  instalou apesar da falha do pm"; fails=$((fails+1)); } || echo "PASS  nada foi instalado quando pm falhou"
run_case "pacote já instalado: aborta sem substituir" already_installed nonzero "já instalado; não será substituído" "storage-test AVD: OK"
grep -q "^adb .*install" "$CASE_DIR/calls.log" && { echo "FAIL  instalou sobre pacote existente"; fails=$((fails+1)); } || echo "PASS  não instalou sobre o pacote existente"
run_case "consulta pm falha na limpeza" pm_fail_cleanup nonzero "consulta pm falhou|remoção não comprovada" "storage-test AVD: OK"
run_case "limpeza das chaves falha" cleanup_fail nonzero "limpeza de chaves e arquivos não comprovada" "storage-test AVD: OK"
run_case "desinstalação falha" uninstall_fail nonzero "desinstalação não reportou Success|ainda instalado" "storage-test AVD: OK"
run_case "demo alterada é detectada" demo_removed nonzero "estado de com.vultus.demo mudou" "storage-test AVD: OK"
run_case "fase falha mas a limpeza roda e o resultado é falha" phase_fail nonzero "FALHA na fase 1.*|storage-test AVD: FALHOU" "storage-test AVD: OK"

run_case "instalação concorrente não pertence ao teste" install_race nonzero "instalação não confirmada" "storage-test AVD: OK"
if grep -Eq '^adb (uninstall|shell am)' "$CASE_DIR/calls.log" || [ ! -f "$CASE_DIR/installed" ]; then
  echo "FAIL  alterou pacote de outra execução"; fails=$((fails+1))
else
  echo "PASS  preservou pacote de outra execução"
fi
VULTUS_INJECT_WORKER_FAILURE=1 run_case "falha alheia não comprova exceção de worker" phase_fail nonzero "FALHA na fase 1" "exceção simulada de worker reprovou"
# Wrong AVD name must abort before anything is installed.
dir="$(mktemp -d)"
out="$(FAKE_DIR="$dir" FAKE_MODE=ok VULTUS_AVD_NAME=Outro_AVD VULTUS_ADB="$HERE/fake-adb.sh" VULTUS_SKIP_BUILD=1 VULTUS_APK="$APK" "$HERE/run-avd.sh" 2>&1)"; rc=$?
if [ "$rc" -ne 0 ] && ! grep -q "^adb .*install" "$dir/calls.log"; then echo "PASS  AVD divergente aborta sem instalar (rc=$rc)"; else echo "FAIL  AVD divergente"; fails=$((fails+1)); fi

[ "$fails" -eq 0 ] && echo "sim-test: todas as simulações passaram" || { echo "sim-test: $fails falha(s)" >&2; exit 1; }
