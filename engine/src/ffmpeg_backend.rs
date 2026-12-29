//! FFmpeg demux + decode backend built on `ffmpeg-sys-next`.
//!
//! A single-threaded pipeline per source: demux with libavformat, decode with
//! libavcodec, convert video to packed RGBA with libswscale and audio to
//! stereo f32 with libswresample. Bounded queues upstream apply natural
//! back-pressure, so no extra threading is needed here.

use crate::core::{Source, SourceError};
use crate::{AudioFrame, DecodedFrame, MediaInfo, StreamOptions, VideoFrame};
use ffmpeg_sys_next as ff;
use std::ffi::{c_int, CString};

fn err_to_string(code: c_int) -> String {
    let mut buf = [0i8; 128];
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

pub fn open_source(url: &str, opts: &StreamOptions) -> Result<Box<dyn Source>, String> {
    unsafe { ff::avformat_network_init() };

    let c_url = CString::new(url).map_err(|_| "invalid URL".to_string())?;
    let mut ic: *mut ff::AVFormatContext = std::ptr::null_mut();
    let mut dict: *mut ff::AVDictionary = std::ptr::null_mut();
    let timeout_us = opts.network_timeout.as_micros().min(i64::MAX as u128) as i64;
    if let Some(ua) = &opts.user_agent {
        set_str(&mut dict, "user_agent", ua);
    }
    if let Some(referrer) = &opts.referer {
        set_str(&mut dict, "referer", referrer);
    }
    set_str(&mut dict, "rw_timeout", &timeout_us.to_string());
    set_str(&mut dict, "reconnect", "1");
    set_str(&mut dict, "reconnect_streamed", "1");
    set_str(&mut dict, "reconnect_delay_max", "5");
    set_str(&mut dict, "timeout", &timeout_us.to_string());

    let ret =
        unsafe { ff::avformat_open_input(&mut ic, c_url.as_ptr(), std::ptr::null(), &mut dict) };
    unsafe { ff::av_dict_free(&mut dict) };
    if ret < 0 {
        return Err(format!("avformat_open_input: {}", err_to_string(ret)));
    }

    if check(
        unsafe { ff::avformat_find_stream_info(ic, std::ptr::null_mut()) },
        "avformat_find_stream_info",
    )
    .is_err()
    {
        unsafe { ff::avformat_close_input(&mut ic) };
        return Err("could not probe the stream".into());
    }

    let mut v_dec: *const ff::AVCodec = std::ptr::null_mut();
    let mut a_dec: *const ff::AVCodec = std::ptr::null_mut();
    let v_index = unsafe {
        ff::av_find_best_stream(
            ic,
            ff::AVMediaType::AVMEDIA_TYPE_VIDEO,
            -1,
            -1,
            &mut v_dec,
            0,
        )
    };
    let a_index = unsafe {
        ff::av_find_best_stream(
            ic,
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
        unsafe { ff::avformat_close_input(&mut ic) };
        return Err("no audio or video stream found".into());
    }

    let duration = {
        let dur = unsafe { (*ic).duration };
        (dur > 0).then(|| dur as f64 / 1_000_000.0) // AV_TIME_BASE = 1e6
    };

    let video = if has_video {
        Some(
            Track::open(
                ic,
                v_index as usize,
                if v_dec.is_null() { None } else { Some(v_dec) },
                "video",
            )
            .map_err(source_err)?,
        )
    } else {
        None
    };
    let audio = if has_audio {
        Some(
            Track::open(
                ic,
                a_index as usize,
                if a_dec.is_null() { None } else { Some(a_dec) },
                "audio",
            )
            .map_err(source_err)?,
        )
    } else {
        None
    };

    let info = MediaInfo {
        has_video,
        has_audio,
        duration,
        seekable: duration.is_some(),
    };
    Ok(Box::new(FfmpegSource {
        ic,
        v_index: v_index.max(0) as usize,
        a_index: a_index.max(0) as usize,
        video,
        audio,
        pkt: unsafe { ff::av_packet_alloc() },
        info,
        drained_eof: false,
    }))
}

fn set_str(dict: &mut *mut ff::AVDictionary, key: &str, value: &str) {
    let key = CString::new(key).unwrap();
    let value = CString::new(value).unwrap();
    unsafe {
        ff::av_dict_set(dict, key.as_ptr(), value.as_ptr(), 0);
    }
}

/// One decoded stream (video or audio) plus its converters.
struct Track {
    kind: ff::AVMediaType,
    ctx: *mut ff::AVCodecContext,
    time_base: f64,
    pending: std::collections::VecDeque<DecodedFrame>,
    sws: Option<*mut ff::SwsContext>,
    video_out: Option<*mut ff::AVFrame>,
    swr: Option<*mut ff::SwrContext>,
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
            check(
                ff::avcodec_parameters_to_context(ctx, codecpar),
                "avcodec_parameters_to_context",
            )?;
            if (*ctx).codec_type == ff::AVMediaType::AVMEDIA_TYPE_VIDEO {
                // Every video source (live channels, movies, series, UHD and
                // VOD) uses this shared decoder. Worker threads let
                // high-frame-rate / 4K HEVC streams decode at real-time speed.
                let threads = std::thread::available_parallelism()
                    .map(|n| n.get().min(8) as c_int)
                    .unwrap_or(0);
                (*ctx).thread_count = threads;
                (*ctx).thread_type = ff::FF_THREAD_FRAME | ff::FF_THREAD_SLICE;
            }
            check(
                ff::avcodec_open2(ctx, codec, std::ptr::null_mut()),
                "avcodec_open2",
            )?;
            let tb = (*st).time_base;
            Ok(Track {
                kind: (*ctx).codec_type,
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
            let ret = unsafe { ff::avcodec_receive_frame(self.ctx, frame) };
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
        let w = (*self.ctx).width.max(1) as usize;
        let h = (*self.ctx).height.max(1) as usize;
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
        let len = w * h * 4;
        let mut rgba = Vec::<u8>::with_capacity(len);
        rgba.set_len(len);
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
            let mut swr: *mut ff::SwrContext = std::ptr::null_mut();
            check(
                ff::swr_alloc_set_opts2(
                    &mut swr,
                    &out_layout,
                    ff::AVSampleFormat::AV_SAMPLE_FMT_FLT,
                    in_rate,
                    &(*frame).ch_layout,
                    (*self.ctx).sample_fmt,
                    in_rate,
                    0,
                    std::ptr::null_mut(),
                ),
                "swr_alloc_set_opts2",
            )?;
            check(ff::swr_init(swr), "swr_init")?;
            self.swr = Some(swr);
        }

        let n = (*frame).nb_samples.max(1) as usize;
        let mut out = vec![0u8; n * 2 * 4];
        let out_ptr = out.as_mut_ptr();
        let mut out_ptrs: [*mut u8; 1] = [out_ptr];
        let in_ptrs = (*frame).extended_data as *mut *const u8;
        let produced = check(
            ff::swr_convert(
                self.swr.unwrap(),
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
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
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
            if let Some(mut swr) = self.swr.take() {
                ff::swr_free(&mut swr);
            }
            ff::avcodec_free_context(&mut self.ctx);
        }
    }
}

struct FfmpegSource {
    ic: *mut ff::AVFormatContext,
    v_index: usize,
    a_index: usize,
    video: Option<Track>,
    audio: Option<Track>,
    pkt: *mut ff::AVPacket,
    info: MediaInfo,
    drained_eof: bool,
}

unsafe impl Send for FfmpegSource {}

impl Drop for FfmpegSource {
    fn drop(&mut self) {
        unsafe {
            self.video.take();
            self.audio.take();
            ff::av_packet_free(&mut self.pkt);
            ff::avformat_close_input(&mut self.ic);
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
            let ret = unsafe { ff::av_read_frame(self.ic, self.pkt) };
            if ret == ff::AVERROR_EOF {
                self.drained_eof = true;
                for track in self.video.as_mut().into_iter().chain(self.audio.as_mut()) {
                    unsafe {
                        ff::avcodec_send_packet(track.ctx, std::ptr::null());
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
                unsafe { ff::avcodec_send_packet(target.ctx, self.pkt) },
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
            unsafe { ff::av_seek_frame(self.ic, -1, ts, ff::AVSEEK_FLAG_BACKWARD) },
            "av_seek_frame",
        )?;
        unsafe {
            for track in self.video.as_mut().into_iter() {
                ff::avcodec_flush_buffers(track.ctx);
                track.pending.clear();
                if let Some(sws) = track.sws.take() {
                    ff::sws_freeContext(sws);
                }
                if let Some(mut out) = track.video_out.take() {
                    ff::av_frame_free(&mut out);
                }
            }
            for track in self.audio.as_mut().into_iter() {
                ff::avcodec_flush_buffers(track.ctx);
                track.pending.clear();
                if let Some(mut swr) = track.swr.take() {
                    ff::swr_free(&mut swr);
                }
            }
        }
        Ok(())
    }
}
