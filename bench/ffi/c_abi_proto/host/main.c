#include <inttypes.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "vultus_c_abi.h"

static uint64_t now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static int cmp_double(const void *a, const void *b) {
    double da = *(const double *)a;
    double db = *(const double *)b;
    return (da > db) - (da < db);
}

static void fill_synthetic_nv21(uint8_t *y, uint8_t *uv, uint32_t w, uint32_t h) {
    for (uint32_t row = 0; row < h; ++row) {
        for (uint32_t col = 0; col < w; ++col) {
            y[(size_t)row * w + col] = (uint8_t)((row * 3 + col * 5) & 0xFF);
        }
    }
    size_t uv_rows = h / 2;
    size_t uv_cols = w;
    for (size_t row = 0; row < uv_rows; ++row) {
        for (size_t col = 0; col < uv_cols; ++col) {
            uv[row * uv_cols + col] = (uint8_t)((row * 7 + col * 11 + 64) & 0xFF);
        }
    }
}

static uint8_t *read_file_bytes(const char *path, size_t *out_len) {
    FILE *f = fopen(path, "rb");
    if (!f) return NULL;
    fseek(f, 0, SEEK_END);
    long sz = ftell(f);
    fseek(f, 0, SEEK_SET);
    if (sz <= 0) {
        fclose(f);
        return NULL;
    }
    uint8_t *buf = (uint8_t *)malloc((size_t)sz);
    if (!buf) {
        fclose(f);
        return NULL;
    }
    size_t n = fread(buf, 1, (size_t)sz, f);
    fclose(f);
    *out_len = n;
    return buf;
}

int main(int argc, char **argv) {
    const uint32_t W = 1280;
    const uint32_t H = 720;
    const size_t y_len = (size_t)W * H;
    const size_t uv_len = (size_t)W * (H / 2);

    uint8_t *y_buf = (uint8_t *)malloc(y_len);
    uint8_t *uv_buf = (uint8_t *)malloc(uv_len);
    if (!y_buf || !uv_buf) {
        fprintf(stderr, "alloc failed\n");
        return 1;
    }
    fill_synthetic_nv21(y_buf, uv_buf, W, H);

    VultusFrameInput valid_in = {
        .width = W,
        .height = H,
        .pixel_format = VULTUS_PIXEL_NV21,
        .yuv_range = VULTUS_YUV_FULL,
        .rotation_degrees = 90,
        .mirrored = true,
        .timestamp_ns = 123456789ULL,
        .y_ptr = y_buf,
        .y_len = y_len,
        .y_stride = W,
        .u_ptr = uv_buf,
        .u_len = uv_len,
        .u_stride = W,
        .u_pixel_stride = 2,
        .v_ptr = NULL,
        .v_len = 0,
        .v_stride = 0,
        .v_pixel_stride = 0,
    };

    VultusFrameResult res;
    VultusProtoError err;
    memset(&res, 0, sizeof(res));
    memset(&err, 0, sizeof(err));

    int32_t rc = vultus_proto_preprocess_frame(&valid_in, &res, &err);
    if (rc != 0) {
        fprintf(stderr, "valid preprocess failed: %u %s %s\n", err.numeric_code,
                err.code_str ? err.code_str : "", err.message ? err.message : "");
        vultus_proto_error_free(&err);
        return 1;
    }
    printf("PREPROCESS_VALID upright=%ux%u tensor_len=%u digest=0x%016" PRIx64 "\n",
           res.upright_width, res.upright_height, res.tensor_len, res.tensor_digest_fnv1a);

    // Invalid stride
    VultusFrameInput invalid_stride = valid_in;
    invalid_stride.y_stride = 640;
    rc = vultus_proto_preprocess_frame(&invalid_stride, &res, &err);
    if (rc == 0) {
        fprintf(stderr, "expected failure on invalid stride\n");
        return 1;
    }
    printf("PREPROCESS_INVALID_STRIDE code=%u str=%s hint=%s\n",
           err.numeric_code, err.code_str ? err.code_str : "",
           err.actionable_hint ? err.actionable_hint : "none");
    vultus_proto_error_free(&err);

    // Invalid rotation
    VultusFrameInput invalid_rot = valid_in;
    invalid_rot.rotation_degrees = 45;
    rc = vultus_proto_preprocess_frame(&invalid_rot, &res, &err);
    if (rc == 0) {
        fprintf(stderr, "expected failure on invalid rotation\n");
        return 1;
    }
    printf("PREPROCESS_INVALID_ROT code=%u str=%s\n",
           err.numeric_code, err.code_str ? err.code_str : "");
    vultus_proto_error_free(&err);

    // Benchmark preprocess_frame (50 warmup + 300 measured)
    const int WARMUP = 50;
    const int ITERS = 300;
    double samples_us[ITERS];
    for (int i = 0; i < WARMUP; ++i) {
        if (vultus_proto_preprocess_frame(&valid_in, &res, &err) != 0) return 1;
    }
    for (int i = 0; i < ITERS; ++i) {
        uint64_t t0 = now_ns();
        if (vultus_proto_preprocess_frame(&valid_in, &res, &err) != 0) return 1;
        uint64_t t1 = now_ns();
        samples_us[i] = (double)(t1 - t0) / 1000.0;
    }
    qsort(samples_us, ITERS, sizeof(double), cmp_double);
    double sum = 0.0;
    for (int i = 0; i < ITERS; ++i) sum += samples_us[i];
    printf("BENCH_PREPROCESS_US p50=%.2f p95=%.2f mean=%.2f\n",
           samples_us[ITERS / 2], samples_us[(size_t)(ITERS * 0.95)], sum / ITERS);

    // Optional model load + real face fixture test
    if (argc >= 5) {
        const char *bf_path = argv[1];
        const char *bf_sha = argv[2];
        const char *sf_path = argv[3];
        const char *sf_sha = argv[4];

        // Bad SHA check
        VultusProtoEngine *bad_eng = NULL;
        rc = vultus_proto_engine_create(
            bf_path,
            "0000000000000000000000000000000000000000000000000000000000000000",
            sf_path, sf_sha, &bad_eng, &err);
        if (rc == 0) {
            fprintf(stderr, "expected integrity error on bad SHA\n");
            return 1;
        }
        printf("LOAD_BAD_SHA code=%u str=%s\n", err.numeric_code, err.code_str ? err.code_str : "");
        vultus_proto_error_free(&err);

        VultusProtoEngine *eng = NULL;
        rc = vultus_proto_engine_create(bf_path, bf_sha, sf_path, sf_sha, &eng, &err);
        if (rc != 0 || !eng) {
            fprintf(stderr, "engine_create failed: %u %s\n", err.numeric_code,
                    err.message ? err.message : "");
            vultus_proto_error_free(&err);
            return 1;
        }

        // Synthetic frame analyze + small bench (5 warmup + 20 iters)
        for (int i = 0; i < 5; ++i) {
            if (vultus_proto_analyze_frame(eng, &valid_in, &res, &err) != 0) return 1;
        }
        double analyze_us[20];
        for (int i = 0; i < 20; ++i) {
            uint64_t t0 = now_ns();
            if (vultus_proto_analyze_frame(eng, &valid_in, &res, &err) != 0) return 1;
            uint64_t t1 = now_ns();
            analyze_us[i] = (double)(t1 - t0) / 1000.0;
        }
        qsort(analyze_us, 20, sizeof(double), cmp_double);
        printf("ANALYZE_SYNTH faces=%u upright=%ux%u tensor_digest=0x%016" PRIx64 " p50_us=%.2f p95_us=%.2f\n",
               res.faces_detected, res.upright_width, res.upright_height, res.tensor_digest_fnv1a,
               analyze_us[10], analyze_us[19]);

        // Optional raw RGB8 face fixture: argv[5]=path argv[6]=w argv[7]=h
        if (argc >= 8) {
            size_t rgb_len = 0;
            uint8_t *rgb = read_file_bytes(argv[5], &rgb_len);
            uint32_t fw = (uint32_t)atoi(argv[6]);
            uint32_t fh = (uint32_t)atoi(argv[7]);
            if (!rgb) {
                fprintf(stderr, "failed reading rgb fixture\n");
                return 1;
            }
            VultusFrameInput face_in = {
                .width = fw,
                .height = fh,
                .pixel_format = VULTUS_PIXEL_RGB8,
                .yuv_range = VULTUS_YUV_FULL,
                .rotation_degrees = 0,
                .mirrored = false,
                .timestamp_ns = 999ULL,
                .y_ptr = rgb,
                .y_len = rgb_len,
                .y_stride = (size_t)fw * 3,
                .u_ptr = NULL,
                .u_len = 0,
                .u_stride = 0,
                .u_pixel_stride = 0,
                .v_ptr = NULL,
                .v_len = 0,
                .v_stride = 0,
                .v_pixel_stride = 0,
            };
            rc = vultus_proto_analyze_frame(eng, &face_in, &res, &err);
            if (rc != 0) {
                fprintf(stderr, "analyze face failed: %s\n", err.message ? err.message : "");
                vultus_proto_error_free(&err);
                free(rgb);
                return 1;
            }
            printf("ANALYZE_FACE faces=%u conf=%.4f bbox=(%.4f,%.4f,%.4f,%.4f) emb_len=%u emb_digest=0x%016" PRIx64 "\n",
                   res.faces_detected, res.top_confidence, res.top_bbox_x, res.top_bbox_y,
                   res.top_bbox_w, res.top_bbox_h, res.embedding_len, res.embedding_digest_fnv1a);
            free(rgb);
        }

        vultus_proto_engine_destroy(eng);
    }

    free(y_buf);
    free(uv_buf);
    return 0;
}
