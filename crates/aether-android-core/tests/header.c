#include "aether_jni.h"
jint (JNICALL *submit)(JNIEnv *, jclass, jobject, jint, jlong) =
    &Java_dev_aetherdeck_engine_NativeBridge_submitTouchFrame;
int32_t (*poll_nal)(uint8_t *, uint32_t, AetherVideoMeta *) = &aether_poll_video_nal;
int32_t (*pull_pcm)(int16_t *, uint32_t) = &aether_pull_audio_pcm;
