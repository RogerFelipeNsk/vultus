#!/usr/bin/env bash
# Simulated `adb` for sim-test.sh (no device). State lives in $FAKE_DIR. Mode in $FAKE_MODE:
#   ok | pm_fail_initial | pm_fail_cleanup | cleanup_fail | uninstall_fail | already_installed |
#   demo_removed | phase_fail
set -u
DIR="${FAKE_DIR:?}"
MODE="${FAKE_MODE:-ok}"
args=("$@")
[ "${args[0]:-}" = "-s" ] && args=("${args[@]:2}")
cmd="${args[0]:-}"; sub="${args[1]:-}"
PKG=com.vultus.storagetest
echo "adb ${args[*]}" >> "$DIR/calls.log"

installed() { [ -f "$DIR/installed" ]; }
pm_list() {
  if [ "$MODE" = pm_fail_initial ] && ! installed; then echo "Error: Could not access the Package Manager" >&2; return 1; fi
  if [ "$MODE" = pm_fail_cleanup ] && [ -f "$DIR/logged" ]; then echo "cmd: Can't find service: package" >&2; return 1; fi
  echo "package:android"
  [ "$MODE" = demo_removed ] && [ -f "$DIR/cleanup_ran" ] || echo "package:com.vultus.demo"
  if installed || [ "$MODE" = already_installed ]; then echo "package:$PKG"; fi
}

case "$cmd" in
  get-state) echo device ;;
  emu) echo "Vultus_API_35"; echo OK ;;
  install)
    if [ "$MODE" = install_race ]; then touch "$DIR/installed"; echo "Failure [INSTALL_FAILED_ALREADY_EXISTS]"; exit 1; fi
    touch "$DIR/installed"; echo "Performing Streamed Install"; echo "Success" ;;
  uninstall)
    if [ "$MODE" = uninstall_fail ]; then echo "Failure [DELETE_FAILED_INTERNAL_ERROR]"; exit 1; fi
    rm -f "$DIR/installed"; echo "Success" ;;
  logcat) touch "$DIR/logged" ;;
  shell)
    case "$sub" in
      getprop) case "${args[2]:-}" in ro.product.cpu.abi) echo arm64-v8a ;; ro.build.version.sdk) echo 35 ;; esac ;;
      pm)
        if [ "${args[2]:-}" = list ] && [ "${args[3]:-}" = packages ]; then
          if [ "${args[4]:-}" = "-U" ]; then echo "package:$PKG uid:10199"; exit 0; fi
          if [ -n "${args[4]:-}" ]; then pm_list | grep "^package:${args[4]}" || true; exit 0; fi
          pm_list
        fi ;;
      am)
        case "${args[2]:-}" in
          force-stop) : ;;
          instrument)
            phase=""; for i in "${!args[@]}"; do [ "${args[$i]}" = phase ] && phase="${args[$((i+1))]}"; done
            if [ "$phase" = cleanup ]; then
              touch "$DIR/cleanup_ran"
              if [ "$MODE" = cleanup_fail ]; then echo "INSTRUMENTATION_RESULT: result=FAIL: simulado"; echo "INSTRUMENTATION_CODE: 0"
              else echo "INSTRUMENTATION_RESULT: cleanup=done"; echo "INSTRUMENTATION_RESULT: result=PASS"; echo "INSTRUMENTATION_CODE: -1"; fi
            elif [ "$MODE" = phase_fail ] && [ "$phase" = 1 ]; then
              echo "INSTRUMENTATION_RESULT: result=FAIL: simulado"; echo "INSTRUMENTATION_CODE: 0"
            else
              echo "INSTRUMENTATION_RESULT: checks=1"; echo "INSTRUMENTATION_RESULT: result=PASS"; echo "INSTRUMENTATION_CODE: -1"
            fi ;;
        esac ;;
      pidof) : ;;
      date*|"date "*) echo "12-19 00:00:00.000" ;;
      *) case "$sub" in date*) echo "12-19 00:00:00.000" ;; esac ;;
    esac ;;
esac
exit 0
