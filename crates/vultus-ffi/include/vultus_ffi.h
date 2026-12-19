#ifndef VULTUS_FFI_H
#define VULTUS_FFI_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct VultusEngineHandle VultusEngineHandle;

typedef enum VultusPixelFormat {
    VULTUS_PIXEL_NV21 = 0,
    VULTUS_PIXEL_NV12 = 1,
    VULTUS_PIXEL_I420 = 2,
    VULTUS_PIXEL_YUV420_888 = 3,
    VULTUS_PIXEL_RGB8 = 4,
    VULTUS_PIXEL_BGRA8 = 5
} VultusPixelFormat;

typedef enum VultusYuvRange {
    VULTUS_YUV_FULL = 0,
    VULTUS_YUV_LIMITED = 1
} VultusYuvRange;

typedef struct VultusFrameInput {
    uint32_t width;
    uint32_t height;
    uint32_t pixel_format;
    uint32_t yuv_range;
    uint16_t rotation_degrees;
    bool mirrored;
    uint64_t timestamp_ns;

    const uint8_t *y_ptr;
    size_t y_len;
    size_t y_stride;

    const uint8_t *u_ptr;
    size_t u_len;
    size_t u_stride;
    size_t u_pixel_stride;

    const uint8_t *v_ptr;
    size_t v_len;
    size_t v_stride;
    size_t v_pixel_stride;
} VultusFrameInput;

typedef struct VultusFrameResult {
    uint32_t upright_width;
    uint32_t upright_height;
    uint32_t tensor_len;
    uint64_t tensor_digest_fnv1a;
    uint32_t faces_detected;
    float top_bbox_x;
    float top_bbox_y;
    float top_bbox_w;
    float top_bbox_h;
    float top_confidence;
    uint32_t embedding_len;
    uint64_t embedding_digest_fnv1a;
} VultusFrameResult;

typedef struct VultusFfiError {
    uint32_t numeric_code;
    char *code_str;
    char *message;
    char *actionable_hint;
} VultusFfiError;

const char *vultus_ffi_version(void);

int32_t vultus_engine_create(
    const char *bf_path,
    const char *bf_sha256_hex,
    const char *sf_path,
    const char *sf_sha256_hex,
    VultusEngineHandle **out_engine,
    VultusFfiError *out_error
);

int32_t vultus_engine_create_detector(
    const char *bf_path,
    const char *bf_sha256_hex,
    VultusEngineHandle **out_engine,
    VultusFfiError *out_error
);

void vultus_engine_destroy(VultusEngineHandle *engine);

int32_t vultus_preprocess_frame(
    const VultusFrameInput *input,
    VultusFrameResult *out_result,
    VultusFfiError *out_error
);

int32_t vultus_analyze_frame(
    const VultusEngineHandle *engine,
    const VultusFrameInput *input,
    VultusFrameResult *out_result,
    VultusFfiError *out_error
);

void vultus_error_free(VultusFfiError *err);

#ifdef __cplusplus
}
#endif

#endif
