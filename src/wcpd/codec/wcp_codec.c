/*
 * wcpd's audio codecs (docs/translator.md): a small C layer over
 *   - FFmpeg's AAC decoders (LGPL-2.1-or-later; built without --enable-gpl/--enable-nonfree): the float
 *     decoder `aac` (the default; on the radio built with VFP/NEON, -mfloat-abi=softfp); the fixed-point `aac_fixed`
 *     (`aac_decoder=fixed` in wcp-audio.txt) only if FFmpeg was built with it (the release build leaves it out for
 *     flash space: a request for it then gets the float one),
 *   - libopus in fixed-point (BSD-3-Clause),
 * so that the Rust side (src/wcpd/src/translate/codec.rs, cargo feature `codecs`) never touches FFmpeg's structs.
 * Built by `scripts/build-all.sh codecs` into libwcpcodec.a, next to libavcodec.a, libavutil.a and libopus.a.
 *
 * Every function returns a negative number (or NULL) on failure and never aborts. Samples are signed 16-bit in
 * the machine's own byte order, interleaved; the Rust side does the byte order of the wire.
 * No libm call in the per-sample paths: the radio's musl is soft-float, so lrintf() & co. would be emulated.
 */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavutil/channel_layout.h>
#include <libavutil/log.h>
#include <libavutil/mem.h>
#include <opus.h>

#include <stdio.h>

#if defined(__ARM_NEON) || defined(__ARM_NEON__)
#include <arm_neon.h>
#define WCP_NEON 1
#endif

static char g_versions[200];

/* "FFmpeg libavcodec x.y.z decoders aac (float, NEON; the default), libopus 1.6.1-fixed fixed-point", with
 * " + aac_fixed" after the float one when FFmpeg was built with the fixed-point decoder too.
 * The words "FFmpeg libavcodec %u.%u.%u decoders" are what scripts/package.py and tests/rehearse.sh look for in
 * the binary to know the decoders are in it. */
const char *wcp_codec_versions(void)
{
    if (!g_versions[0]) {
#ifdef WCP_NEON
        const char *fl = "aac (float, NEON; the default)";
#else
        const char *fl = "aac (float; the default)";
#endif
        if (!avcodec_find_decoder_by_name("aac")) fl = "no float aac";
        const char *fx = avcodec_find_decoder_by_name("aac_fixed") ? " + aac_fixed" : "";
        snprintf(g_versions, sizeof g_versions, "FFmpeg libavcodec %u.%u.%u decoders %s%s, %s fixed-point",
                 LIBAVCODEC_VERSION_MAJOR, LIBAVCODEC_VERSION_MINOR, LIBAVCODEC_VERSION_MICRO, fl, fx,
                 opus_get_version_string());
    }
    return g_versions;
}

/* ---------- AAC-LC (FFmpeg aac / aac_fixed) ---------- */

struct wcp_aac {
    AVCodecContext *ctx;
    AVPacket *pkt;
    AVFrame *frame;
    int channels;
    const char *name;
};

static int freq_index(int rate)
{
    static const int rates[] = { 96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350 };
    for (int i = 0; i < 13; i++)
        if (rates[i] == rate) return i;
    return -1;
}

/* The 2-byte AudioSpecificConfig of plain AAC-LC (object type 2, no SBR): what a raw access unit needs. */
int wcp_aac_asc(int rate, int channels, uint8_t out[2])
{
    int fi = freq_index(rate);
    if (fi < 0 || channels < 1 || channels > 7) return -1;
    out[0] = (uint8_t)((2 << 3) | (fi >> 1));
    out[1] = (uint8_t)(((fi & 1) << 7) | (channels << 3));
    return 2;
}

void wcp_aac_close(struct wcp_aac *h)
{
    if (!h) return;
    av_frame_free(&h->frame);
    av_packet_free(&h->pkt);
    avcodec_free_context(&h->ctx);
    free(h);
}

/* prefer_fixed: 0 = the float decoder `aac` if this build has it, else `aac_fixed`; 1 = the other way round (a
 * build without `aac_fixed` gives the float one; wcp_aac_name says which runs). */
struct wcp_aac *wcp_aac_open2(int rate, int channels, int prefer_fixed)
{
    uint8_t asc[2];
    av_log_set_level(AV_LOG_QUIET);
    if (wcp_aac_asc(rate, channels, asc) < 0) return NULL;
    const char *first = prefer_fixed ? "aac_fixed" : "aac", *second = prefer_fixed ? "aac" : "aac_fixed";
    const AVCodec *c = avcodec_find_decoder_by_name(first);
    if (!c) c = avcodec_find_decoder_by_name(second);
    if (!c) return NULL;
    struct wcp_aac *h = calloc(1, sizeof *h);
    if (!h) return NULL;
    h->channels = channels;
    h->name = c->name;
    h->ctx = avcodec_alloc_context3(c);
    h->pkt = av_packet_alloc();
    h->frame = av_frame_alloc();
    if (!h->ctx || !h->pkt || !h->frame) goto fail;
    h->ctx->extradata = av_mallocz(2 + AV_INPUT_BUFFER_PADDING_SIZE);
    if (!h->ctx->extradata) goto fail;
    memcpy(h->ctx->extradata, asc, 2);
    h->ctx->extradata_size = 2;
    h->ctx->sample_rate = rate;
    av_channel_layout_default(&h->ctx->ch_layout, channels);
    if (avcodec_open2(h->ctx, c, NULL) < 0) goto fail;
    return h;
fail:
    wcp_aac_close(h);
    return NULL;
}

struct wcp_aac *wcp_aac_open(int rate, int channels)
{
    return wcp_aac_open2(rate, channels, 0);
}

/* The FFmpeg decoder this handle runs ("aac" or "aac_fixed"). */
const char *wcp_aac_name(const struct wcp_aac *h)
{
    return h && h->name ? h->name : "";
}

/* float -> s16: round(x * 32768) with saturation, computed as the NEON path does it (Q31, truncated toward zero
 * and saturated, then a rounding, saturating narrowing shift by 16), so both paths give the same samples. */
static inline int16_t f2s16(float v)
{
    float f = v * 2147483648.0f;
    int64_t s;
    if (!(f == f)) s = 0;
    else if (f >= 2147483648.0f) s = INT32_MAX;
    else if (f <= -2147483648.0f) s = INT32_MIN;
    else s = (int32_t)f;
    s = (s + (1 << 15)) >> 16;
    return (int16_t)(s > 32767 ? 32767 : s < -32768 ? -32768 : s);
}

/* One decoded frame (planar) -> interleaved s16 at out, n frames; fch = the frame's channels. */
static void to_s16(const struct wcp_aac *h, const AVFrame *fr, int fch, int16_t *out, int n)
{
    int ch = h->channels, i = 0;
    if (fr->format == AV_SAMPLE_FMT_S32P) {
#ifdef WCP_NEON
        if (ch == 2 && fch >= 2) {
            const int32_t *l = (const int32_t *)fr->extended_data[0], *r = (const int32_t *)fr->extended_data[1];
            for (; i + 8 <= n; i += 8) {
                int16x8x2_t o;
                o.val[0] = vcombine_s16(vshrn_n_s32(vld1q_s32(l + i), 16), vshrn_n_s32(vld1q_s32(l + i + 4), 16));
                o.val[1] = vcombine_s16(vshrn_n_s32(vld1q_s32(r + i), 16), vshrn_n_s32(vld1q_s32(r + i + 4), 16));
                vst2q_s16(out + i * 2, o);
            }
        }
#endif
        for (; i < n; i++)
            for (int c = 0; c < ch; c++)
                out[i * ch + c] = (int16_t)(((const int32_t *)fr->extended_data[c < fch ? c : fch - 1])[i] >> 16);
    } else {
#ifdef WCP_NEON
        if (ch == 2 && fch >= 2) {
            const float *l = (const float *)fr->extended_data[0], *r = (const float *)fr->extended_data[1];
            for (; i + 8 <= n; i += 8) {
                int16x8x2_t o;
                o.val[0] = vcombine_s16(vqrshrn_n_s32(vcvtq_n_s32_f32(vld1q_f32(l + i), 31), 16),
                                        vqrshrn_n_s32(vcvtq_n_s32_f32(vld1q_f32(l + i + 4), 31), 16));
                o.val[1] = vcombine_s16(vqrshrn_n_s32(vcvtq_n_s32_f32(vld1q_f32(r + i), 31), 16),
                                        vqrshrn_n_s32(vcvtq_n_s32_f32(vld1q_f32(r + i + 4), 31), 16));
                vst2q_s16(out + i * 2, o);
            }
        }
#endif
        for (; i < n; i++)
            for (int c = 0; c < ch; c++)
                out[i * ch + c] = f2s16(((const float *)fr->extended_data[c < fch ? c : fch - 1])[i]);
    }
}

/* One raw access unit -> up to `max_frames` interleaved frames in `out` (channels as opened).
 * Returns the number of frames (samples per channel), 0 if the decoder gave nothing yet, < 0 on error. */
int wcp_aac_decode(struct wcp_aac *h, const uint8_t *in, int len, int16_t *out, int max_frames)
{
    if (!h || !in || len <= 0 || len > 1 << 16) return -1;
    uint8_t *buf = av_malloc((size_t)len + AV_INPUT_BUFFER_PADDING_SIZE);
    if (!buf) return -2;
    memcpy(buf, in, (size_t)len);
    memset(buf + len, 0, AV_INPUT_BUFFER_PADDING_SIZE);
    av_packet_unref(h->pkt);
    if (av_packet_from_data(h->pkt, buf, len) < 0) {
        av_free(buf);
        return -3;
    }
    int r = avcodec_send_packet(h->ctx, h->pkt);
    av_packet_unref(h->pkt);
    if (r < 0) return -4;
    int total = 0;
    for (;;) {
        r = avcodec_receive_frame(h->ctx, h->frame);
        if (r == AVERROR(EAGAIN) || r == AVERROR_EOF) break;
        if (r < 0) return total ? total : -5;
        int n = h->frame->nb_samples;
        int fch = h->frame->ch_layout.nb_channels;
        if ((h->frame->format != AV_SAMPLE_FMT_S32P && h->frame->format != AV_SAMPLE_FMT_FLTP) || fch < 1) {
            av_frame_unref(h->frame);
            return -6;
        }
        if (n > max_frames - total) n = max_frames - total;
        to_s16(h, h->frame, fch, out + total * h->channels, n);
        total += n;
        av_frame_unref(h->frame);
    }
    return total;
}

/* ---------- Opus (libopus, fixed point) ---------- */

void *wcp_opus_dec_open(int rate, int channels)
{
    int err = 0;
    OpusDecoder *d = opus_decoder_create(rate, channels, &err);
    return err == OPUS_OK ? d : NULL;
}

/* One packet (NULL/0 = a lost packet: the decoder conceals it) -> frames per channel, < 0 on error. */
int wcp_opus_decode(void *h, const uint8_t *in, int len, int16_t *out, int max_frames)
{
    if (!h) return -1;
    return opus_decode((OpusDecoder *)h, len > 0 ? in : NULL, len > 0 ? len : 0, out, max_frames, 0);
}

void wcp_opus_dec_close(void *h)
{
    if (h) opus_decoder_destroy((OpusDecoder *)h);
}

/* application: 0 = VoIP (speech, the microphone), 1 = audio */
void *wcp_opus_enc_open(int rate, int channels, int bitrate, int application)
{
    int err = 0;
    OpusEncoder *e = opus_encoder_create(rate, channels, application ? OPUS_APPLICATION_AUDIO : OPUS_APPLICATION_VOIP, &err);
    if (err != OPUS_OK) return NULL;
    if (bitrate > 0) opus_encoder_ctl(e, OPUS_SET_BITRATE(bitrate));
    /* the radio's single Cortex-A9 core also re-keys the screen: a low complexity is plenty for speech.
     * 3 instead of 5: Siri took 2.3 ms per 20 ms frame at 5 on the radio (8-12 % of the core, FIFO 51 above touch);
     * enc_us in the logs shows the cost per call or Siri turn */
    opus_encoder_ctl(e, OPUS_SET_COMPLEXITY(3));
    return e;
}

/* `frames` samples per channel (a legal Opus frame: 2.5/5/10/20/40/60 ms) -> packet bytes, < 0 on error. */
int wcp_opus_encode(void *h, const int16_t *pcm, int frames, uint8_t *out, int max_bytes)
{
    if (!h) return -1;
    return opus_encode((OpusEncoder *)h, pcm, frames, out, max_bytes);
}

void wcp_opus_enc_close(void *h)
{
    if (h) opus_encoder_destroy((OpusEncoder *)h);
}
