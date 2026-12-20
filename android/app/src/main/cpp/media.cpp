// API 29+ decoder and sink. Kotlin selects a hardware decoder by name.
// The only codec buffer ever mapped here is compressed input.
#include "aether_jni.h"
#include <aaudio/AAudio.h>
#include <android/native_window_jni.h>
#include <media/NdkMediaCodec.h>
#include <media/NdkMediaFormat.h>
#include <atomic>
#include <climits>
#include <mutex>
#include <pthread.h>

extern "C" void aether_note_video_output(uint64_t timestamp_us);

namespace {
constexpr int kCodecError = -10;
constexpr int kAudioError = -11;
constexpr int kStreamError = -12;
static_assert(std::atomic<int>::is_always_lock_free);
static_assert(std::atomic<bool>::is_always_lock_free);

const char* mime(int codec) {
    switch (codec) {
        case AETHER_AVC: return "video/avc";
        case AETHER_HEVC: return "video/hevc";
        case AETHER_AV1: return "video/av01";
        default: return nullptr;
    }
}

// Lifecycle is serialized off the audio and decoder threads. The process has
// exactly one active Session. Stopping joins both consumers before Rust drop.
class Playback {
    std::mutex lifecycle;
    AMediaCodec* video = nullptr;
    ANativeWindow* window = nullptr;
    AAudioStream* audio = nullptr;
    pthread_t worker{};
    bool started = false;
    bool joined = true;
    int codecId = 0;
    std::atomic<bool> live{false};
    std::atomic<int> status{AETHER_OFFLINE};

    void fail(int code) {
        int old = AETHER_OK;
        status.compare_exchange_strong(old, code);
        live.store(false);
    }

    static aaudio_data_callback_result_t pull(AAudioStream*, void* user,
                                               void* out, int32_t frames) {
        auto& self = *static_cast<Playback*>(user);
        if (frames <= 0 || out == nullptr) {
            self.fail(kAudioError);
            return AAUDIO_CALLBACK_RESULT_STOP;
        }
        const int n = aether_pull_audio_pcm(static_cast<int16_t*>(out),
                                             static_cast<uint32_t>(frames));
        if (n < 0) self.fail(n);
        return self.live.load() ? AAUDIO_CALLBACK_RESULT_CONTINUE
                                : AAUDIO_CALLBACK_RESULT_STOP;
    }
    static void audioFault(AAudioStream*, void* user, aaudio_result_t) {
        // AAudio disallows closing a stream from its error callback.
        static_cast<Playback*>(user)->fail(kAudioError);
    }
    bool openAudio(aaudio_sharing_mode_t sharing) {
        AAudioStreamBuilder* b = nullptr;
        if (AAudio_createStreamBuilder(&b) != AAUDIO_OK) return false;
        AAudioStreamBuilder_setDirection(b, AAUDIO_DIRECTION_OUTPUT);
        AAudioStreamBuilder_setSampleRate(b, 48000);
        AAudioStreamBuilder_setChannelCount(b, 2);
        AAudioStreamBuilder_setFormat(b, AAUDIO_FORMAT_PCM_I16);
        AAudioStreamBuilder_setUsage(b, AAUDIO_USAGE_GAME);
        AAudioStreamBuilder_setSharingMode(b, sharing);
        AAudioStreamBuilder_setPerformanceMode(b, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
        AAudioStreamBuilder_setAllowedCapturePolicy(b, AAUDIO_ALLOW_CAPTURE_BY_NONE);
        AAudioStreamBuilder_setDataCallback(b, pull, this);
        AAudioStreamBuilder_setErrorCallback(b, audioFault, this);
        const auto result = AAudioStreamBuilder_openStream(b, &audio);
        AAudioStreamBuilder_delete(b);
        if (result != AAUDIO_OK) {
            audio = nullptr;
            return false;
        }
        if (AAudioStream_getFormat(audio) != AAUDIO_FORMAT_PCM_I16 ||
            AAudioStream_getSampleRate(audio) != 48000 ||
            AAudioStream_getChannelCount(audio) != 2) {
            AAudioStream_close(audio);
            audio = nullptr;
            return false;
        }
        const int burst = AAudioStream_getFramesPerBurst(audio);
        if (burst > 0 && burst <= INT_MAX / 2)
            AAudioStream_setBufferSizeInFrames(audio, burst * 2);
        return true;
    }
    bool configure(const char* name, int width, int height, int fps, int unitLimit) {
        video = AMediaCodec_createCodecByName(name);
        if (!video) return false;
        AMediaFormat* format = AMediaFormat_new();
        if (!format) return false;
        AMediaFormat_setString(format, AMEDIAFORMAT_KEY_MIME, mime(codecId));
        AMediaFormat_setInt32(format, AMEDIAFORMAT_KEY_WIDTH, width);
        AMediaFormat_setInt32(format, AMEDIAFORMAT_KEY_HEIGHT, height);
        AMediaFormat_setInt32(format, AMEDIAFORMAT_KEY_FRAME_RATE, fps);
        AMediaFormat_setInt32(format, AMEDIAFORMAT_KEY_MAX_INPUT_SIZE, unitLimit);
        AMediaFormat_setInt32(format, "low-latency", 1);
        AMediaFormat_setInt32(format, "operating-rate", SHRT_MAX);
        AMediaFormat_setInt32(format, "priority", 0);
        const auto result = AMediaCodec_configure(video, format, window, nullptr, 0);
        AMediaFormat_delete(format);
        if (result != AMEDIA_OK) return false;
        started = AMediaCodec_start(video) == AMEDIA_OK;
        return started;
    }
    static void* run(void* user) {
        static_cast<Playback*>(user)->pump();
        return nullptr;
    }
    void pump() {
        ssize_t index = -1;
        bool primed = false;
        while (live.load()) {
            if (index < 0) index = AMediaCodec_dequeueInputBuffer(video, 0);
            if (index >= 0) {
                size_t capacity = 0;
                auto* dst = AMediaCodec_getInputBuffer(video, index, &capacity);
                if (!dst || capacity == 0 || capacity > UINT32_MAX) {
                    fail(kCodecError);
                    return;
                }
                AetherVideoMeta meta{};
                const int n = aether_poll_video_nal(dst, static_cast<uint32_t>(capacity), &meta);
                if (n < 0) {
                    fail(n);
                    return;
                }
                if (n > 0) {
                    if (meta.codec != codecId || !(meta.flags & AETHER_END_OF_FRAME)) {
                        fail(kStreamError);
                        return;
                    }
                    // Wait for an access point with in-band configuration
                    // after every surface lifecycle change.
                    if (!primed && !(meta.flags & AETHER_KEY_FRAME)) continue;
                    if (AMediaCodec_queueInputBuffer(video, index, 0,
                            static_cast<size_t>(n), meta.timestamp_us, 0) != AMEDIA_OK) {
                        fail(kCodecError);
                        return;
                    }
                    primed = true;
                    index = -1;
                }
            } else if (index != AMEDIACODEC_INFO_TRY_AGAIN_LATER) {
                fail(kCodecError);
                return;
            }
            // Always drain output, even when no new AU is available. A
            // bounded microsecond wait avoids spinning on an idle pipeline.
            AMediaCodecBufferInfo info{};
            const ssize_t out = AMediaCodec_dequeueOutputBuffer(video, &info, 750);
            if (out >= 0) {
                const bool render = !(info.flags & AMEDIACODEC_BUFFER_FLAG_CODEC_CONFIG)
                                 && !(info.flags & AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM);
                if (AMediaCodec_releaseOutputBuffer(video, out, render) != AMEDIA_OK) {
                    fail(kCodecError);
                    return;
                }
                if (render && info.presentationTimeUs >= 0)
                    aether_note_video_output(static_cast<uint64_t>(info.presentationTimeUs));
                if (info.flags & AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM) {
                    fail(AETHER_OFFLINE);
                    return;
                }
            } else if (out != AMEDIACODEC_INFO_TRY_AGAIN_LATER &&
                       out != AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED &&
                       out != AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED) {
                fail(kCodecError);
                return;
            }
        }
    }
    void teardown() {
        live.store(false);
        if (!joined) {
            pthread_join(worker, nullptr);
            joined = true;
        }
        if (audio) {
            AAudioStream_requestStop(audio);
            AAudioStream_close(audio);
            audio = nullptr;
        }
        if (video) {
            if (started) AMediaCodec_stop(video);
            AMediaCodec_delete(video);
            started = false;
            video = nullptr;
        }
        if (window) {
            ANativeWindow_release(window);
            window = nullptr;
        }
    }
public:
    int start(JNIEnv* env, jobject surface, jstring decoder, int id, int width,
              int height, int fps, int unitLimit) {
        std::lock_guard<std::mutex> lock(lifecycle);
        if (window) return AETHER_FULL;
        if (!surface || !decoder || !mime(id) ||
            width <= 0 || height <= 0 || width > 8192 || height > 8192 ||
            !(fps == 60 || fps == 90 || fps == 120 || fps == 144) ||
            unitLimit <= 0 || unitLimit > 4 * 1024 * 1024) return AETHER_INVALID;
        window = ANativeWindow_fromSurface(env, surface);
        if (!window) return AETHER_INVALID;
        codecId = id;
        const char* name = env->GetStringUTFChars(decoder, nullptr);
        const bool configured = name && configure(name, width, height, fps, unitLimit);
        if (name) env->ReleaseStringUTFChars(decoder, name);
        status.store(AETHER_OK);
        if (!configured) fail(kCodecError);
        else if (!openAudio(AAUDIO_SHARING_MODE_EXCLUSIVE) &&
                 !openAudio(AAUDIO_SHARING_MODE_SHARED)) fail(kAudioError);
        else {
            live.store(true);
            if (AAudioStream_requestStart(audio) != AAUDIO_OK) fail(kAudioError);
            else if (pthread_create(&worker, nullptr, run, this) != 0) fail(kCodecError);
            else joined = false;
        }
        const int result = status.load();
        if (result != AETHER_OK) teardown();
        return result;
    }
    void stop() {
        std::lock_guard<std::mutex> lock(lifecycle);
        teardown();
        status.store(AETHER_OFFLINE);
    }
    int code() const { return status.load(); }
};

Playback playback;
}

extern "C" JNIEXPORT jint JNICALL
Java_dev_aetherdeck_engine_NativeBridge_startPlayback(
        JNIEnv* env, jclass, jobject surface, jstring name, jint id, jint width,
        jint height, jint fps, jint unitLimit) {
    return playback.start(env, surface, name, id, width, height, fps, unitLimit);
}
extern "C" JNIEXPORT void JNICALL
Java_dev_aetherdeck_engine_NativeBridge_stopPlayback(JNIEnv*, jclass) {
    playback.stop();
}
extern "C" JNIEXPORT jint JNICALL
Java_dev_aetherdeck_engine_NativeBridge_playbackStatus(JNIEnv*, jclass) {
    return playback.code();
}
