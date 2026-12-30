//! FFmpeg demux + decode backend built on `ffmpeg-sys-next`.
//!
//! A single-threaded pipeline per source: demux with libavformat, decode with
//! libavcodec, convert video to packed RGBA with libswscale and audio to
//! stereo f32 with libswresample. Bounded queues upstream apply natural
//! back-pressure, so no extra threading is needed here.

use crate::core::{Source, SourceError};
use crate::{AudioFrame, DecodedFrame, MediaInfo, StreamOptions, VideoFrame};
use ffmpeg_sys_next as ff;
use playback_policy::FilteringProxy;
use std::ffi::{c_char, c_int, CString};

struct FormatContext(*mut ff::AVFormatContext);

impl Drop for FormatContext {
    fn drop(&mut self) {
        #[cfg(test)]
        FORMAT_CONTEXT_DROPS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        unsafe { ff::avformat_close_input(&mut self.0) };
    }
}

struct CodecContext(*mut ff::AVCodecContext);

impl Drop for CodecContext {
    fn drop(&mut self) {
        #[cfg(test)]
        CODEC_CONTEXT_DROPS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        unsafe { ff::avcodec_free_context(&mut self.0) };
    }
}

struct SwrContext(*mut ff::SwrContext);

impl Drop for SwrContext {
    fn drop(&mut self) {
        #[cfg(test)]
        SWR_CONTEXT_DROPS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        unsafe { ff::swr_free(&mut self.0) };
    }
}

#[cfg(test)]
static FORMAT_CONTEXT_DROPS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static CODEC_CONTEXT_DROPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static SWR_CONTEXT_DROPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn create_swr(
    out_layout: &ff::AVChannelLayout,
    out_format: ff::AVSampleFormat,
    out_rate: c_int,
    in_layout: &ff::AVChannelLayout,
    in_format: ff::AVSampleFormat,
    in_rate: c_int,
) -> Result<SwrContext, SourceError> {
    unsafe {
        let mut raw: *mut ff::SwrContext = std::ptr::null_mut();
        let ret = ff::swr_alloc_set_opts2(
            &mut raw,
            out_layout,
            out_format,
            out_rate,
            in_layout,
            in_format,
            in_rate,
            0,
            std::ptr::null_mut(),
        );
        if raw.is_null() {
            check(ret, "swr_alloc_set_opts2")?;
            return Err(SourceError::Failed(
                "swr_alloc_set_opts2 returned no context".into(),
            ));
        }
        // Own the context before any further fallible call. If allocation
        // reported failure or swr_init fails, the guard releases it.
        let swr = SwrContext(raw);
        check(ret, "swr_alloc_set_opts2")?;
        check(ff::swr_init(swr.0), "swr_init")?;
        Ok(swr)
    }
}

fn err_to_string(code: c_int) -> String {
    let mut buf = [0 as c_char; 128];
    unsafe {
        if ff::av_strerror(code, buf.as_mut_ptr(), buf.len()) == 0 {
            std::ffi::CStr::from_ptr(buf.as_ptr())
                .to_string_lossy()
                .into_owned()
        } else {
            format!("ffmpeg error {code}")
        }
    }
}

fn source_err(error: SourceError) -> String {
    match error {
        SourceError::Eof => "unexpected end of stream".to_string(),
        SourceError::Failed(message) => message,
    }
}

fn check(code: c_int, what: &str) -> Result<c_int, SourceError> {
    if code < 0 {
        Err(SourceError::Failed(format!(
            "{what}: {}",
            err_to_string(code)
        )))
    } else {
        Ok(code)
    }
}

const MAX_VIDEO_DIMENSION: u32 = 8192;
const MAX_VIDEO_PIXELS: u64 = 16_777_216;

/// Validates stream-derived dimensions and computes the tightly packed RGBA
/// buffer size without overflow. Rejects pathological metadata before memory
/// is reserved.
fn checked_frame_buffer_len(width: u32, height: u32) -> Result<usize, SourceError> {
    if width == 0 || height == 0 {
        return Err(SourceError::Failed("invalid video dimensions".into()));
    }
    if width > MAX_VIDEO_DIMENSION || height > MAX_VIDEO_DIMENSION {
        return Err(SourceError::Failed(format!(
            "video dimensions {width}x{height} exceed the supported limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .filter(|pixels| *pixels <= MAX_VIDEO_PIXELS)
        .ok_or_else(|| {
            SourceError::Failed(format!(
                "video dimensions {width}x{height} exceed the supported pixel limit"
            ))
        })?;
    let bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| SourceError::Failed("video frame buffer size overflowed".into()))?;
    usize::try_from(bytes)
        .map_err(|_| SourceError::Failed("video frame buffer is too large".into()))
}

pub fn open_source(url: &str, opts: &StreamOptions) -> Result<Box<dyn Source>, String> {
    playback_policy::validate_media_url(url, opts.policy)?;
    let proxy = FilteringProxy::start_for(opts.policy)?;
    unsafe { ff::avformat_network_init() };

    let c_url = CString::new(url).map_err(|_| "invalid URL".to_string())?;
    let mut ic: *mut ff::AVFormatContext = std::ptr::null_mut();
    let mut dict: *mut ff::AVDictionary = std::ptr::null_mut();
    let timeout_us = opts.network_timeout.as_micros().min(i64::MAX as u128) as i64;
    let set_result = (|| -> Result<(), String> {
        if let Some(ua) = &opts.user_agent {
            set_str(&mut dict, "user_agent", ua)?;
        }
        if let Some(referrer) = &opts.referer {
            set_str(&mut dict, "referer", referrer)?;
        }
        set_str(&mut dict, "rw_timeout", &timeout_us.to_string())?;
        set_str(&mut dict, "reconnect", "1")?;
        set_str(&mut dict, "reconnect_streamed", "1")?;
        set_str(&mut dict, "reconnect_delay_max", "5")?;
        set_str(&mut dict, "timeout", &timeout_us.to_string())?;
        set_str(
            &mut dict,
            "protocol_whitelist",
            playback_policy::protocol_whitelist_for_url(url, opts.policy),
        )?;
        if let Some(proxy) = proxy.as_ref() {
            set_str(&mut dict, "http_proxy", &proxy.url())?;
        }
        Ok(())
    })();
    if let Err(error) = set_result {
        unsafe { ff::av_dict_free(&mut dict) };
        return Err(error);
    }

    let ret =
        unsafe { ff::avformat_open_input(&mut ic, c_url.as_ptr(), std::ptr::null(), &mut dict) };
    unsafe { ff::av_dict_free(&mut dict) };
    if ret < 0 {
        return Err(format!("avformat_open_input: {}", err_to_string(ret)));
    }
    let ic = FormatContext(ic);

    if check(
        unsafe { ff::avformat_find_stream_info(ic.0, std::ptr::null_mut()) },
        "avformat_find_stream_info",
    )
    .is_err()
    {
        return Err("could not probe the stream".into());
    }

    build_source(ic, proxy).map_err(source_err)
}

fn build_source(
    ic: FormatContext,
    proxy: Option<FilteringProxy>,
) -> Result<Box<dyn Source>, SourceError> {
    let mut v_dec: *const ff::AVCodec = std::ptr::null_mut();
    let mut a_dec: *const ff::AVCodec = std::ptr::null_mut();
    let v_index = unsafe {
        ff::av_find_best_stream(
            ic.0,
            ff::AVMediaType::AVMEDIA_TYPE_VIDEO,
            -1,
            -1,
            &mut v_dec,
            0,
        )
    };
    let a_index = unsafe {
        ff::av_find_best_stream(
            ic.0,
            ff::AVMediaType::AVMEDIA_TYPE_AUDIO,
            -1,
            -1,
            &mut a_dec,
            0,
        )
    };

    let has_video = v_index >= 0;
    let has_audio = a_index >= 0;
    if !has_video && !has_audio {
        return Err(SourceError::Failed("no audio or video stream found".into()));
    }

    let duration = {
        let dur = unsafe { (*ic.0).duration };
        (dur > 0).then_some(dur as f64 / 1_000_000.0) // AV_TIME_BASE = 1e6
    };

    let video = if has_video {
        Some(Track::open(
            ic.0,
            v_index as usize,
            if v_dec.is_null() { None } else { Some(v_dec) },
            "video",
        )?)
    } else {
        None
    };
    let audio = if has_audio {
        Some(Track::open(
            ic.0,
            a_index as usize,
            if a_dec.is_null() { None } else { Some(a_dec) },
            "audio",
        )?)
    } else {
        None
    };

    let info = MediaInfo {
        has_video,
        has_audio,
        duration,
        seekable: duration.is_some(),
    };
    let pkt = unsafe { ff::av_packet_alloc() };
    if pkt.is_null() {
        return Err(SourceError::Failed("av_packet_alloc failed".into()));
    }
    Ok(Box::new(FfmpegSource {
        ic,
        v_index: v_index.max(0) as usize,
        a_index: a_index.max(0) as usize,
        video,
        audio,
        pkt,
        info,
        drained_eof: false,
        _proxy: proxy,
    }))
}

fn set_str(dict: &mut *mut ff::AVDictionary, key: &str, value: &str) -> Result<(), String> {
    let key = CString::new(key).map_err(|_| "Invalid stream option key.".to_string())?;
    let value = CString::new(value).map_err(|_| "Invalid stream header value.".to_string())?;
    let ret = unsafe { ff::av_dict_set(dict, key.as_ptr(), value.as_ptr(), 0) };
    if ret < 0 {
        return Err("Could not apply stream network options.".into());
    }
    Ok(())
}

/// One decoded stream (video or audio) plus its converters.
struct Track {
    kind: ff::AVMediaType,
    ctx: CodecContext,
    time_base: f64,
    pending: std::collections::VecDeque<DecodedFrame>,
    sws: Option<*mut ff::SwsContext>,
    video_out: Option<*mut ff::AVFrame>,
    swr: Option<SwrContext>,
}

unsafe impl Send for Track {}

impl Track {
    fn open(
        ic: *mut ff::AVFormatContext,
        index: usize,
        decoder: Option<*const ff::AVCodec>,
        label: &str,
    ) -> Result<Track, SourceError> {
        unsafe {
            if (*ic).nb_streams as usize <= index {
                return Err(SourceError::Failed(format!("missing {label} stream")));
            }
            let st = *(*ic).streams.add(index);
            let codecpar = (*st).codecpar;
            let codec = match decoder {
                Some(c) if !c.is_null() => c,
                _ => ff::avcodec_find_decoder((*codecpar).codec_id),
            };
            if codec.is_null() {
                return Err(SourceError::Failed(format!("no {label} decoder available")));
            }
            let ctx = ff::avcodec_alloc_context3(codec);
            if ctx.is_null() {
                return Err(SourceError::Failed(format!(
                    "could not allocate {label} decoder context"
                )));
            }
            let ctx = CodecContext(ctx);
            check(
                ff::avcodec_parameters_to_context(ctx.0, codecpar),
                "avcodec_parameters_to_context",
            )?;
            if (*ctx.0).codec_type == ff::AVMediaType::AVMEDIA_TYPE_VIDEO {
                if (*ctx.0).width > 0 && (*ctx.0).height > 0 {
                    checked_frame_buffer_len((*ctx.0).width as u32, (*ctx.0).height as u32)?;
                }
                // Every video source (live channels, movies, series, UHD and
                // VOD) uses this shared decoder. Worker threads let
                // high-frame-rate / 4K HEVC streams decode at real-time speed.
                let threads = std::thread::available_parallelism()
                    .map(|n| n.get().min(8) as c_int)
                    .unwrap_or(0);
                (*ctx.0).thread_count = threads;
                (*ctx.0).thread_type = ff::FF_THREAD_FRAME | ff::FF_THREAD_SLICE;
            }
            check(
                ff::avcodec_open2(ctx.0, codec, std::ptr::null_mut()),
                "avcodec_open2",
            )?;
            let tb = (*st).time_base;
            Ok(Track {
                kind: (*ctx.0).codec_type,
                ctx,
                time_base: if tb.num > 0 && tb.den > 0 {
                    tb.num as f64 / tb.den as f64
                } else {
                    1.0 / 90_000.0
                },
                pending: std::collections::VecDeque::new(),
                sws: None,
                video_out: None,
                swr: None,
            })
        }
    }

    /// Drains every frame the decoder currently holds into the pending queue.
    fn pump(&mut self) -> Result<(), SourceError> {
        loop {
            let mut frame = unsafe { ff::av_frame_alloc() }.cast::<ff::AVFrame>();
            let ret = unsafe { ff::avcodec_receive_frame(self.ctx.0, frame) };
            if ret < 0 {
                unsafe { ff::av_frame_free(&mut frame) };
                if ret == ff::AVERROR_EOF || ret == ff::AVERROR(ff::EAGAIN) {
                    break;
                }
                return Err(SourceError::Failed(format!(
                    "avcodec_receive_frame: {}",
                    err_to_string(ret)
                )));
            }
            let decoded = self.convert_frame(frame);
            unsafe { ff::av_frame_free(&mut frame) };
            if let Some(d) = decoded? {
                self.pending.push_back(d);
            }
        }
        Ok(())
    }

    fn convert_frame(
        &mut self,
        frame: *mut ff::AVFrame,
    ) -> Result<Option<DecodedFrame>, SourceError> {
        unsafe {
            if self.kind == ff::AVMediaType::AVMEDIA_TYPE_VIDEO {
                self.convert_video(frame)
            } else {
                self.convert_audio(frame)
            }
        }
    }

    unsafe fn convert_video(
        &mut self,
        frame: *mut ff::AVFrame,
    ) -> Result<Option<DecodedFrame>, SourceError> {
        let width = (*self.ctx.0).width.max(1) as u32;
        let height = (*self.ctx.0).height.max(1) as u32;
        let len = checked_frame_buffer_len(width, height)?;
        let w = width as usize;
        let h = height as usize;
        if self.sws.is_none() {
            // Dynamic swscale context: keeps the source resolution and reads
            // colour range/matrix metadata directly from every decoded frame.
            let sws = ff::sws_alloc_context();
            if sws.is_null() {
                return Err(SourceError::Failed("sws_alloc_context failed".into()));
            }
            (*sws).flags = ff::SwsFlags::SWS_BILINEAR as u32;
            (*sws).threads = std::thread::available_parallelism()
                .map(|n| n.get().min(16) as c_int)
                .unwrap_or(0);
            let out = ff::av_frame_alloc();
            if out.is_null() {
                ff::sws_freeContext(sws);
                return Err(SourceError::Failed("av_frame_alloc failed".into()));
            }
            self.sws = Some(sws);
            self.video_out = Some(out);
        }
        let out = self.video_out.unwrap();
        (*out).width = w as c_int;
        (*out).height = h as c_int;
        (*out).format = ff::AVPixelFormat::AV_PIX_FMT_RGBA as c_int;
        // Preserve the stream's colour space, primaries and transfer curve;
        // only expand the YUV range/matrix into full-range RGB for display.
        (*out).colorspace = (*frame).colorspace;
        (*out).color_primaries = (*frame).color_primaries;
        (*out).color_trc = (*frame).color_trc;
        (*out).color_range = ff::AVColorRange::AVCOL_RANGE_JPEG;
        let mut rgba = Vec::<u8>::new();
        rgba.try_reserve_exact(len).map_err(|_| {
            SourceError::Failed("not enough memory for a decoded video frame".into())
        })?;
        rgba.resize(len, 0);
        let dst_ptr = rgba.as_mut_ptr();
        (*out).data[0] = dst_ptr;
        (*out).linesize[0] = (w * 4) as c_int;
        check(
            ff::sws_scale_frame(self.sws.unwrap(), out, frame),
            "sws_scale_frame",
        )?;
        if (*out).data[0] != dst_ptr {
            // swscale allocated its own buffer; copy it out and release it so
            // the next frame uses our caller-provided buffer again.
            let row_bytes = w * 4;
            let stride = (*out).linesize[0] as usize;
            let src = (*out).data[0];
            for y in 0..h {
                std::ptr::copy_nonoverlapping(
                    src.add(y * stride),
                    rgba.as_mut_ptr().add(y * row_bytes),
                    row_bytes,
                );
            }
            ff::av_frame_unref(out);
        }
        let pts = if (*frame).pts >= 0 {
            (*frame).pts as f64 * self.time_base
        } else {
            0.0
        };
        Ok(Some(DecodedFrame::Video(VideoFrame {
            rgba,
            width: w as u32,
            height: h as u32,
            pts,
        })))
    }

    unsafe fn convert_audio(
        &mut self,
        frame: *mut ff::AVFrame,
    ) -> Result<Option<DecodedFrame>, SourceError> {
        let in_rate = (*frame).sample_rate;
        let in_channels = (*frame).ch_layout.nb_channels;
        if in_rate <= 0 || in_channels <= 0 {
            return Ok(None);
        }
        if self.swr.is_none() {
            let mut out_layout: ff::AVChannelLayout = std::mem::zeroed();
            ff::av_channel_layout_default(&mut out_layout, 2); // stereo
            let swr = create_swr(
                &out_layout,
                ff::AVSampleFormat::AV_SAMPLE_FMT_FLT,
                in_rate,
                &(*frame).ch_layout,
                (*self.ctx.0).sample_fmt,
                in_rate,
            )?;
            self.swr = Some(swr);
        }

        let n = (*frame).nb_samples.max(1) as usize;
        let mut out = vec![0u8; n * 2 * 4];
        let out_ptr = out.as_mut_ptr();
        let mut out_ptrs: [*mut u8; 1] = [out_ptr];
        let in_ptrs = (*frame).extended_data as *mut *const u8;
        let produced = check(
            ff::swr_convert(
                self.swr.as_ref().expect("resampler initialized").0,
                out_ptrs.as_mut_ptr(),
                n as c_int,
                in_ptrs,
                n as c_int,
            ),
            "swr_convert",
        )?;
        if produced <= 0 {
            return Ok(None);
        }
        let len = produced as usize * 2 * 4;
        let samples: Vec<f32> = out[..len]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        let pts = if (*frame).pts >= 0 {
            (*frame).pts as f64 * self.time_base
        } else {
            0.0
        };
        Ok(Some(DecodedFrame::Audio(AudioFrame {
            samples,
            sample_rate: in_rate as u32,
            pts,
        })))
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        unsafe {
            if let Some(sws) = self.sws.take() {
                ff::sws_freeContext(sws);
            }
            if let Some(mut out) = self.video_out.take() {
                ff::av_frame_free(&mut out);
            }
        }
    }
}

struct FfmpegSource {
    ic: FormatContext,
    v_index: usize,
    a_index: usize,
    video: Option<Track>,
    audio: Option<Track>,
    pkt: *mut ff::AVPacket,
    info: MediaInfo,
    drained_eof: bool,
    _proxy: Option<FilteringProxy>,
}

unsafe impl Send for FfmpegSource {}

impl Drop for FfmpegSource {
    fn drop(&mut self) {
        self.video.take();
        self.audio.take();
        unsafe {
            ff::av_packet_free(&mut self.pkt);
        }
    }
}

impl Source for FfmpegSource {
    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn next_frame(&mut self) -> Result<DecodedFrame, SourceError> {
        loop {
            // Decode whatever the decoders already have, keeping every frame.
            if let Some(track) = self.video.as_mut() {
                track.pump()?;
                if let Some(frame) = track.pending.pop_front() {
                    return Ok(frame);
                }
            }
            if let Some(track) = self.audio.as_mut() {
                track.pump()?;
                if let Some(frame) = track.pending.pop_front() {
                    return Ok(frame);
                }
            }

            if self.drained_eof {
                return Err(SourceError::Eof);
            }
            let ret = unsafe { ff::av_read_frame(self.ic.0, self.pkt) };
            if ret == ff::AVERROR_EOF {
                self.drained_eof = true;
                for track in self.video.as_mut().into_iter().chain(self.audio.as_mut()) {
                    unsafe {
                        ff::avcodec_send_packet(track.ctx.0, std::ptr::null());
                    }
                }
                continue;
            }
            check(ret, "av_read_frame")?;

            let stream_index = unsafe { (*self.pkt).stream_index } as usize;
            let target = if stream_index == self.v_index {
                self.video.as_mut()
            } else if stream_index == self.a_index {
                self.audio.as_mut()
            } else {
                unsafe { ff::av_packet_unref(self.pkt) };
                continue;
            };
            let target = match target {
                Some(t) => t,
                None => {
                    unsafe { ff::av_packet_unref(self.pkt) };
                    continue;
                }
            };
            check(
                unsafe { ff::avcodec_send_packet(target.ctx.0, self.pkt) },
                "avcodec_send_packet",
            )?;
            unsafe { ff::av_packet_unref(self.pkt) };
        }
    }

    fn seek(&mut self, seconds: f64) -> Result<(), SourceError> {
        if !self.info.seekable {
            return Err(SourceError::Failed("stream is not seekable".into()));
        }
        let ts = (seconds * 1_000_000.0) as i64; // AV_TIME_BASE
        check(
            unsafe { ff::av_seek_frame(self.ic.0, -1, ts, ff::AVSEEK_FLAG_BACKWARD) },
            "av_seek_frame",
        )?;
        unsafe {
            for track in self.video.as_mut().into_iter() {
                ff::avcodec_flush_buffers(track.ctx.0);
                track.pending.clear();
                if let Some(sws) = track.sws.take() {
                    ff::sws_freeContext(sws);
                }
                if let Some(mut out) = track.video_out.take() {
                    ff::av_frame_free(&mut out);
                }
            }
            for track in self.audio.as_mut().into_iter() {
                ff::avcodec_flush_buffers(track.ctx.0);
                track.pending.clear();
                track.swr = None;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_source, checked_frame_buffer_len, CodecContext, FormatContext, Track,
        CODEC_CONTEXT_DROPS, FORMAT_CONTEXT_DROPS, MAX_VIDEO_DIMENSION, MAX_VIDEO_PIXELS,
        SWR_CONTEXT_DROPS,
    };
    use crate::StreamOptions;
    use ffmpeg_sys_next as ff;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn accepts_uhd_and_common_frame_sizes() {
        assert_eq!(
            checked_frame_buffer_len(1920, 1080).unwrap(),
            1920 * 1080 * 4
        );
        assert_eq!(
            checked_frame_buffer_len(3840, 2160).unwrap(),
            3840 * 2160 * 4
        );
        assert_eq!(
            checked_frame_buffer_len(4096, 2160).unwrap(),
            4096 * 2160 * 4
        );
    }

    #[test]
    fn rejects_zero_and_oversized_dimensions_without_overflow() {
        assert!(checked_frame_buffer_len(0, 1080).is_err());
        assert!(checked_frame_buffer_len(MAX_VIDEO_DIMENSION + 1, 1).is_err());
        assert!(checked_frame_buffer_len(8192, 8192).is_err());
        assert!(checked_frame_buffer_len(u32::MAX, u32::MAX).is_err());
        assert!((MAX_VIDEO_DIMENSION as u64).pow(2) > MAX_VIDEO_PIXELS);
    }

    #[test]
    fn failed_track_setup_releases_format_and_codec_contexts() {
        unsafe {
            let raw = ff::avformat_alloc_context();
            assert!(!raw.is_null());
            let stream = ff::avformat_new_stream(raw, std::ptr::null());
            if stream.is_null() {
                let mut guard = FormatContext(raw);
                ff::avformat_close_input(&mut guard.0);
                panic!("avformat_new_stream failed");
            }
            let par = (*stream).codecpar;
            assert!(!par.is_null());
            (*par).codec_type = ff::AVMediaType::AVMEDIA_TYPE_VIDEO;
            (*par).codec_id = ff::AVCodecID::AV_CODEC_ID_H264;
            (*par).width = (MAX_VIDEO_DIMENSION + 1) as i32;
            (*par).height = 1080;
            (*stream).time_base = ff::AVRational { num: 1, den: 30 };
            assert!(!ff::avcodec_find_decoder(ff::AVCodecID::AV_CODEC_ID_H264).is_null());

            let format_before = FORMAT_CONTEXT_DROPS.load(Ordering::SeqCst);
            let codec_before = CODEC_CONTEXT_DROPS.load(Ordering::SeqCst);
            let result = build_source(FormatContext(raw), None);
            assert!(result.is_err());
            drop(result);
            assert_eq!(
                CODEC_CONTEXT_DROPS.load(Ordering::SeqCst),
                codec_before + 1,
                "rejected video dimensions must free the codec context"
            );
            assert_eq!(
                FORMAT_CONTEXT_DROPS.load(Ordering::SeqCst),
                format_before + 1,
                "failed track setup must close the format context"
            );
        }
    }

    #[test]
    fn failed_audio_resampler_init_releases_swr_context() {
        unsafe {
            let raw_ctx = ff::avcodec_alloc_context3(std::ptr::null());
            assert!(!raw_ctx.is_null());
            // AV_SAMPLE_FMT_NONE is accepted by swr_alloc_set_opts2's option
            // setter but rejected by swr_init, exercising the exact failure
            // path that previously leaked the allocated SwrContext.
            (*raw_ctx).sample_fmt = ff::AVSampleFormat::AV_SAMPLE_FMT_NONE;
            let mut frame = ff::av_frame_alloc();
            assert!(!frame.is_null());
            (*frame).sample_rate = 48_000;
            ff::av_channel_layout_default(&mut (*frame).ch_layout, 2);
            (*frame).nb_samples = 16;

            let mut track = Track {
                kind: ff::AVMediaType::AVMEDIA_TYPE_AUDIO,
                ctx: CodecContext(raw_ctx),
                time_base: 1.0,
                pending: std::collections::VecDeque::new(),
                sws: None,
                video_out: None,
                swr: None,
            };
            let before = SWR_CONTEXT_DROPS.load(Ordering::SeqCst);
            let result = track.convert_audio(frame);
            assert!(result.is_err(), "fail swr_init for invalid input format");
            assert_eq!(
                SWR_CONTEXT_DROPS.load(Ordering::SeqCst),
                before + 1,
                "failed swr_init must release the allocated SwrContext"
            );
            assert!(track.swr.is_none());

            ff::av_frame_free(&mut frame);
            drop(track);
            let after_track_drop = SWR_CONTEXT_DROPS.load(Ordering::SeqCst);
            assert_eq!(
                after_track_drop,
                before + 1,
                "failed track setup must not retain a resampler"
            );
        }
    }

    #[test]
    fn rtsp_without_local_consent_fails_closed_before_connecting() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let options = StreamOptions {
            user_agent: None,
            referer: None,
            network_timeout: Duration::from_millis(500),
            policy: playback_policy::PlaybackPolicy::default(),
        };
        let error = match super::open_source(&format!("rtsp://{addr}/live"), &options) {
            Err(error) => error,
            Ok(_) => panic!("RTSP without local-network consent must fail closed"),
        };
        assert!(error.contains("RTSP streams require"), "{error}");
        assert!(listener.accept().is_err(), "RTSP socket was contacted");
    }

    #[test]
    fn rtsp_initial_connection_uses_lower_transport_without_redirect_scheme() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let (connected_tx, connected_rx) = mpsc::channel();
        let accept_thread = std::thread::spawn(move || {
            for _ in 0..400 {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = connected_tx.send(());
                        drop(stream);
                        return;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => return,
                }
            }
        });
        let options = StreamOptions {
            user_agent: None,
            referer: None,
            network_timeout: Duration::from_millis(500),
            policy: playback_policy::PlaybackPolicy::new(true, false),
        };
        let result = super::open_source(&format!("rtsp://{addr}/live"), &options);
        assert!(result.is_err());
        assert!(
            connected_rx.recv_timeout(Duration::from_secs(1)).is_ok(),
            "RTSP demuxer did not open the initial TCP transport"
        );
        accept_thread.join().unwrap();
    }

    #[test]
    fn rtsp_redirect_is_rejected_before_contacting_redirect_target() {
        let redirect_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        redirect_listener.set_nonblocking(true).unwrap();
        let redirect_addr = redirect_listener.local_addr().unwrap();
        let first_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        first_listener.set_nonblocking(true).unwrap();
        let first_addr = first_listener.local_addr().unwrap();
        let server_thread = std::thread::spawn(move || {
            for _ in 0..400 {
                match first_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                        let mut request = Vec::new();
                        let mut byte = [0u8; 1];
                        while !request.ends_with(b"\r\n\r\n") {
                            match stream.read(&mut byte) {
                                Ok(1) => request.push(byte[0]),
                                _ => break,
                            }
                        }
                        let text = String::from_utf8_lossy(&request);
                        let cseq = text
                            .lines()
                            .find(|line| line.to_ascii_lowercase().starts_with("cseq:"))
                            .and_then(|line| line.split_once(':'))
                            .map(|(_, value)| value.trim().to_string())
                            .unwrap_or_else(|| "1".into());
                        let response = format!(
                            "RTSP/1.0 302 Found\r\nCSeq: {cseq}\r\nLocation: rtsp://{redirect_addr}/live\r\n\r\n"
                        );
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.flush();
                        return;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => return,
                }
            }
        });
        let options = StreamOptions {
            user_agent: None,
            referer: None,
            network_timeout: Duration::from_millis(500),
            policy: playback_policy::PlaybackPolicy::new(true, false),
        };
        let result = super::open_source(&format!("rtsp://{first_addr}/live"), &options);
        assert!(result.is_err());
        server_thread.join().unwrap();
        assert!(
            redirect_listener.accept().is_err(),
            "RTSP redirect target must not be contacted"
        );
    }
}
