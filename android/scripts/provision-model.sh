#!/usr/bin/env bash
set -euo pipefail

EXPECTED_SHA256="2d83bf713a7bf67b1d8d65b3d4eb297a4f1029bce51cf0d9f7723046648f10a7"
EXPECTED_SIZE="425659"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ANDROID_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
REPO_ROOT="$(cd "${ANDROID_DIR}/.." && pwd)"

SRC_MODEL="${REPO_ROOT}/models/cache/blazeface-short-range-onnx/blaze_face_short_range.onnx"
DST_DIR="${ANDROID_DIR}/demo/ProvisionedModels"
DST_MODEL="${DST_DIR}/blaze_face_short_range.onnx"

if [[ "${1:-}" == "--clean" ]]; then
  rm -f "${DST_MODEL}" "${DST_MODEL}.tmp"
  echo "Modelo BlazeFace provisionado removido de ${DST_DIR}"
  exit 0
fi

if [[ ! -f "${SRC_MODEL}" ]]; then
  echo "erro: modelo BlazeFace ausente em ${SRC_MODEL}" >&2
  echo "Execute na raiz do repositório:" >&2
  echo "  cargo xtask fetch-models --only blazeface-short-range-tflite && cargo xtask convert-models" >&2
  exit 1
fi

ACTUAL_SIZE="$(wc -c < "${SRC_MODEL}" | tr -d '[:space:]')"
if [[ "${ACTUAL_SIZE}" != "${EXPECTED_SIZE}" ]]; then
  echo "erro: tamanho inesperado em ${SRC_MODEL}: esperado ${EXPECTED_SIZE} B, obtido ${ACTUAL_SIZE} B" >&2
  exit 1
fi

ACTUAL_SHA256="$(shasum -a 256 "${SRC_MODEL}" | awk '{print $1}')"
if [[ "${ACTUAL_SHA256}" != "${EXPECTED_SHA256}" ]]; then
  echo "erro: SHA-256 divergente em ${SRC_MODEL}: esperado ${EXPECTED_SHA256}, obtido ${ACTUAL_SHA256}" >&2
  exit 1
fi

mkdir -p "${DST_DIR}"
TMP_MODEL="${DST_MODEL}.tmp"
cp -f "${SRC_MODEL}" "${TMP_MODEL}"
DST_SHA256="$(shasum -a 256 "${TMP_MODEL}" | awk '{print $1}')"
if [[ "${DST_SHA256}" != "${EXPECTED_SHA256}" ]]; then
  rm -f "${TMP_MODEL}"
  echo "erro: falha de integridade após cópia para ${DST_MODEL}" >&2
  exit 1
fi
mv -f "${TMP_MODEL}" "${DST_MODEL}"

echo "Modelo BlazeFace provisionado e verificado (sha256=${EXPECTED_SHA256}): ${DST_MODEL}"
