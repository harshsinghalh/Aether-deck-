#ifndef AETHERDECK_JNI_V1_H
#define AETHERDECK_JNI_V1_H
#include <jni.h>
#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#define AD_ASSERT static_assert
#else
#define AD_ASSERT _Static_assert
#endif

#define AETHER_ABI_VERSION 1
#define AETHER_TOUCH_CAPACITY 512
#define AETHER_TOUCH_LIMIT 10
#define AETHER_KEY_FRAME 1
#define AETHER_END_OF_FRAME 2
#define AETHER_AVC 1
#define AETHER_HEVC 2
#define AETHER_AV1 3

enum AetherStatus {
    AETHER_OK = 0,
    AETHER_INVALID = -1,
    AETHER_OFFLINE = -2,
    AETHER_FULL = -3,
    AETHER_TOO_SMALL = -4
};

typedef struct AetherVideoMeta {
    uint64_t timestamp_us;
    uint32_t sequence;
    uint16_t flags;
    uint8_t codec;
    uint8_t reserved;
} AetherVideoMeta;
AD_ASSERT(sizeof(AetherVideoMeta) == 16, "video metadata ABI");
AD_ASSERT(offsetof(AetherVideoMeta, sequence) == 8, "sequence offset");
AD_ASSERT(offsetof(AetherVideoMeta, flags) == 12, "flags offset");
AD_ASSERT(offsetof(AetherVideoMeta, codec) == 14, "codec offset");

/* @JvmStatic external fun submitTouchFrame(frame: ByteBuffer, count: Int, tsUs: Long): Int
 * Read count (1..10) packed eight-byte contacts starting at address zero of
 * the direct buffer, regardless of position. The call retains no Java pointers.
 * Returns AETHER_OK or negative AetherStatus. One producer per session. */
JNIEXPORT jint JNICALL Java_dev_aetherdeck_engine_NativeBridge_submitTouchFrame(
    JNIEnv *env, jclass bridge, jobject direct_byte_buffer, jint count, jlong ts_us);

/* Single consumer. Positive byte count for one access unit, zero if empty,
 * negative status on failure. Too small leaves the next unit queued.
 * out_ptr and out_meta must be disjoint and valid for this call. */
int32_t aether_poll_video_nal(uint8_t *out_ptr, uint32_t max_len, AetherVideoMeta *out_meta);

/* Single consumer. Interleaved 48 kHz stereo PCM i16. Capacity is 2 * frames
 * samples. Returns frames actually read. Silence fills any unread tail.
 * Zero-length reads are permitted. Valid output is silenced on disconnect. */
int32_t aether_pull_audio_pcm(int16_t *out_ptr, uint32_t frames);

#ifdef __cplusplus
}
#endif
#undef AD_ASSERT
#endif
