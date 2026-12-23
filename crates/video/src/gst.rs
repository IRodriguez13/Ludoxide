//! Decoding and sound on Linux with the system's GStreamer: whatever H.264
//! and AAC decoders the distribution installed, and its default sound output
//! (PipeWire, PulseAudio or ALSA).
//!
//! It's loaded when the first video plays, never linked or shipped: the app
//! starts without it, and no codec comes with us. Only its public C API is
//! declared here.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

type Result<T, E = String> = std::result::Result<T, E>;
type Obj = *mut c_void;

const STATE_NULL: c_int = 1;
const STATE_READY: c_int = 2;
const STATE_PAUSED: c_int = 3;
const STATE_PLAYING: c_int = 4;
const STATE_CHANGE_FAILURE: c_int = 0;
const FORMAT_TIME: c_int = 3;
const MESSAGE_ERROR: c_uint = 1 << 1;
const FACTORY_DECODER: u64 = 1;
const RANK_MARGINAL: c_int = 64;
const PAD_SINK: c_int = 2;

const SECOND: f64 = 1_000_000_000.0;
/// Added to every time given to a decoder: a track's first samples may start
/// a little before zero, and GStreamer's times can't.
const SHIFT: f64 = 10.0;
/// Samples about this many times the last one's size may wait for the decoder.
const PENDING: u64 = 4;
/// A decoder that takes this long over one sample is stuck.
const STUCK: Duration = Duration::from_secs(3);

/// The public head of `GstBuffer` (stable for all of GStreamer 1.x).
#[repr(C)]
struct Buffer {
    mini_type: usize,
    refcount: c_int,
    lockstate: c_int,
    flags: c_uint,
    funcs: [*const c_void; 3],
    priv_uint: c_uint,
    priv_pointer: *const c_void,
    pool: *const c_void,
    pts: u64,
    dts: u64,
    duration: u64,
}

/// The public head of `GError`.
#[repr(C)]
struct GError {
    domain: u32,
    code: c_int,
    message: *const c_char,
}

macro_rules! api {
    ($($lib:ident { $($name:ident($($arg:ty),*) $(-> $ret:ty)?;)* })*) => {
        struct Api { $($($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*)* }
        impl Api {
            fn load() -> Result<Api, libloading::Error> {
                // SAFETY: the system's own libraries, with the signatures
                // their headers declare. They are never unloaded.
                unsafe {
                    Ok(Api { $($($name: {
                        static LIB: OnceLock<libloading::Library> = OnceLock::new();
                        let lib = match LIB.get() {
                            Some(l) => l,
                            None => {
                                let l = libloading::Library::new(lib::$lib)?;
                                LIB.get_or_init(|| l)
                            }
                        };
                        *lib.get(concat!(stringify!($name), "\0").as_bytes())?
                    },)*)* })
                }
            }
        }
    };
}

#[allow(non_upper_case_globals)]
mod lib {
    pub const core: &str = "libgstreamer-1.0.so.0";
    pub const app: &str = "libgstapp-1.0.so.0";
    pub const glib: &str = "libglib-2.0.so.0";
}

api! {
    core {
        gst_init_check(*mut c_int, *mut c_void, *mut *mut GError) -> c_int;
        gst_parse_launch(*const c_char, *mut *mut GError) -> Obj;
        gst_bin_get_by_name(Obj, *const c_char) -> Obj;
        gst_element_set_state(Obj, c_int) -> c_int;
        gst_element_query_position(Obj, c_int, *mut i64) -> c_int;
        gst_element_get_bus(Obj) -> Obj;
        gst_bus_pop_filtered(Obj, c_uint) -> Obj;
        gst_message_parse_error(Obj, *mut *mut GError, *mut *mut c_char);
        gst_object_unref(Obj);
        gst_mini_object_unref(Obj);
        gst_buffer_new_allocate(*const c_void, usize, *const c_void) -> *mut Buffer;
        gst_buffer_fill(*mut Buffer, usize, *const c_void, usize) -> usize;
        gst_buffer_get_size(*mut Buffer) -> usize;
        gst_buffer_extract(*mut Buffer, usize, *mut c_void, usize) -> usize;
        gst_sample_get_buffer(Obj) -> *mut Buffer;
        gst_sample_get_caps(Obj) -> Obj;
        gst_caps_from_string(*const c_char) -> Obj;
        gst_caps_get_structure(Obj, c_uint) -> Obj;
        gst_structure_get_int(Obj, *const c_char, *mut c_int) -> c_int;
        gst_util_set_object_arg(Obj, *const c_char, *const c_char);
        gst_element_factory_list_get_elements(u64, c_int) -> Obj;
        gst_element_factory_list_filter(Obj, Obj, c_int, c_int) -> Obj;
        gst_plugin_feature_list_free(Obj);
    }
    app {
        gst_app_src_push_buffer(Obj, *mut Buffer) -> c_int;
        gst_app_src_end_of_stream(Obj) -> c_int;
        gst_app_src_get_current_level_bytes(Obj) -> u64;
        gst_app_sink_try_pull_sample(Obj, u64) -> Obj;
        gst_app_sink_is_eos(Obj) -> c_int;
    }
    glib {
        g_error_free(*mut GError);
        g_free(*mut c_void);
    }
}

fn api() -> Result<&'static Api> {
    static API: OnceLock<Result<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let api = Api::load().map_err(|e| {
            tracing::info!("video: {e}");
            "install GStreamer from your distribution to play videos".to_string()
        })?;
        let mut err = null_mut();
        // SAFETY: no arguments to parse; `err` is taken by `error_text`.
        if unsafe { (api.gst_init_check)(null_mut(), null_mut(), &mut err) } == 0 {
            return Err(error_text(&api, err));
        }
        Ok(api)
    })
    .as_ref()
    .map_err(Clone::clone)
}

fn error_text(api: &Api, err: *mut GError) -> String {
    if err.is_null() {
        return "GStreamer failed".into();
    }
    // SAFETY: a GError we own, with a NUL-terminated message.
    unsafe {
        let text = CStr::from_ptr((*err).message).to_string_lossy().into_owned();
        (api.g_error_free)(err);
        text
    }
}

pub fn init_thread() -> Result<()> {
    api().map(|_| ())
}

/// Is there a decoder for this format?
fn can_decode(api: &Api, caps: &CStr) -> bool {
    // SAFETY: both lists and the caps are ours to free; a null list is empty.
    unsafe {
        let caps = (api.gst_caps_from_string)(caps.as_ptr());
        let all = (api.gst_element_factory_list_get_elements)(FACTORY_DECODER, RANK_MARGINAL);
        let fit = (api.gst_element_factory_list_filter)(all, caps, PAD_SINK, 0);
        let found = !fit.is_null();
        (api.gst_plugin_feature_list_free)(fit);
        (api.gst_plugin_feature_list_free)(all);
        (api.gst_mini_object_unref)(caps);
        found
    }
}

/// A running pipeline, with its elements named `src` and `sink` or `vol`.
struct Pipeline {
    api: &'static Api,
    pipe: Obj,
    bus: Obj,
    src: Obj,
    /// The decoded samples (a decoder) or the volume (the sound output).
    end: Obj,
}

impl Pipeline {
    fn new(description: &str, end: &CStr) -> Result<Self> {
        let api = api()?;
        let text = CString::new(description).map_err(|e| e.to_string())?;
        let mut err = null_mut();
        // SAFETY: valid strings; every object is checked and released in `drop`.
        unsafe {
            let pipe = (api.gst_parse_launch)(text.as_ptr(), &mut err);
            if pipe.is_null() || !err.is_null() {
                if !pipe.is_null() {
                    (api.gst_object_unref)(pipe);
                }
                return Err(error_text(api, err));
            }
            let p = Self {
                api,
                pipe,
                bus: (api.gst_element_get_bus)(pipe),
                src: (api.gst_bin_get_by_name)(pipe, c"src".as_ptr()),
                end: (api.gst_bin_get_by_name)(pipe, end.as_ptr()),
            };
            if p.bus.is_null() || p.src.is_null() || p.end.is_null() {
                return Err("GStreamer pipeline without its ends".into());
            }
            Ok(p)
        }
    }

    fn state(&self, state: c_int) -> Result<()> {
        // SAFETY: a live pipeline.
        if unsafe { (self.api.gst_element_set_state)(self.pipe, state) } == STATE_CHANGE_FAILURE {
            self.check()?;
            return Err("GStreamer could not start".into());
        }
        Ok(())
    }

    /// The error the pipeline stopped with, if it did.
    fn check(&self) -> Result<()> {
        // SAFETY: the message is ours to release, and so is what it's parsed into.
        unsafe {
            let msg = (self.api.gst_bus_pop_filtered)(self.bus, MESSAGE_ERROR);
            if msg.is_null() {
                return Ok(());
            }
            let (mut err, mut debug) = (null_mut(), null_mut());
            (self.api.gst_message_parse_error)(msg, &mut err, &mut debug);
            (self.api.gst_mini_object_unref)(msg);
            (self.api.g_free)(debug.cast());
            Err(error_text(self.api, err))
        }
    }

    fn push(&self, data: &[u8], pts: f64, dur: f64) -> Result<()> {
        // SAFETY: a new buffer of that size, given away to `src`.
        unsafe {
            let b = (self.api.gst_buffer_new_allocate)(null(), data.len(), null());
            if b.is_null() {
                return Err("out of memory".into());
            }
            (self.api.gst_buffer_fill)(b, 0, data.as_ptr().cast(), data.len());
            (*b).pts = (pts.max(0.0) * SECOND) as u64;
            (*b).duration = (dur.max(0.0) * SECOND) as u64;
            if (self.api.gst_app_src_push_buffer)(self.src, b) != 0 {
                self.check()?;
                return Err("GStreamer stopped".into());
            }
        }
        Ok(())
    }

    /// Bytes given to `src` that nobody has taken yet.
    fn pending(&self) -> u64 {
        // SAFETY: a live appsrc.
        unsafe { (self.api.gst_app_src_get_current_level_bytes)(self.src) }
    }

    /// The next decoded sample: its time, its bytes, and its size in pixels
    /// when it's a picture.
    fn pull(&self, wait: Duration) -> Option<(f64, Vec<u8>, c_int, c_int)> {
        // SAFETY: the sample is ours until released; its buffer and caps live
        // as long as it does, and `extract` writes at most `size` bytes.
        unsafe {
            let s = (self.api.gst_app_sink_try_pull_sample)(self.end, wait.as_nanos() as u64);
            if s.is_null() {
                return None;
            }
            let (b, caps) = ((self.api.gst_sample_get_buffer)(s), (self.api.gst_sample_get_caps)(s));
            let mut out = None;
            if !b.is_null() && !caps.is_null() {
                let size = (self.api.gst_buffer_get_size)(b);
                let mut data = Vec::<u8>::with_capacity(size);
                let n = (self.api.gst_buffer_extract)(b, 0, data.as_mut_ptr().cast(), size);
                data.set_len(n.min(size));
                let fmt = (self.api.gst_caps_get_structure)(caps, 0);
                let (mut w, mut h) = (0, 0);
                (self.api.gst_structure_get_int)(fmt, c"width".as_ptr(), &mut w);
                (self.api.gst_structure_get_int)(fmt, c"height".as_ptr(), &mut h);
                let pts = if (*b).pts == u64::MAX { 0.0 } else { (*b).pts as f64 / SECOND };
                out = Some((pts - SHIFT, data, w, h));
            }
            (self.api.gst_mini_object_unref)(s);
            out
        }
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        // SAFETY: stopped first, then each reference we hold is released once.
        unsafe {
            (self.api.gst_element_set_state)(self.pipe, STATE_NULL);
            for o in [self.src, self.end, self.bus, self.pipe] {
                if !o.is_null() {
                    (self.api.gst_object_unref)(o);
                }
            }
        }
    }
}

type Decoded = (f64, Vec<u8>, c_int, c_int);

/// Samples in, decoded samples out: what pictures and sound share.
struct Decoder {
    description: String,
    p: Pipeline,
    /// Something went in since the last restart.
    fed: bool,
}

impl Decoder {
    fn new(caps: &str, convert: &str) -> Result<Self> {
        // `decodebin` picks the best decoder that works here, hardware included.
        let description = format!("appsrc name=src format=time max-bytes=0 caps=\"{caps}\" ! decodebin ! {convert} ! appsink name=sink sync=false async=false");
        Ok(Self { p: Self::open(&description)?, description, fed: false })
    }

    fn open(description: &str) -> Result<Pipeline> {
        let p = Pipeline::new(description, c"sink")?;
        p.state(STATE_PLAYING)?;
        Ok(p)
    }

    fn decode(&mut self, data: &[u8], pts: f64, dur: f64, mut out: impl FnMut(Decoded)) -> Result<()> {
        let step = (|| {
            self.p.check()?;
            self.p.push(data, pts + SHIFT, dur)?;
            self.fed = true;
            // Take what's ready; wait only for a decoder that fell behind.
            let since = Instant::now();
            loop {
                while let Some(d) = self.p.pull(Duration::ZERO) {
                    out(d);
                }
                if self.p.pending() <= PENDING * data.len() as u64 {
                    return Ok(());
                }
                if let Some(d) = self.p.pull(Duration::from_millis(5)) {
                    out(d);
                }
                self.p.check()?;
                if since.elapsed() > STUCK {
                    return Err("the decoder is stuck".to_string());
                }
            }
        })();
        if step.is_err() {
            // It takes nothing more after an error: ready for the next key frame.
            self.restart();
        }
        step
    }

    fn drain(&mut self, mut out: impl FnMut(Decoded)) -> Result<()> {
        if !self.fed {
            return Ok(());
        }
        // SAFETY: live elements.
        unsafe { (self.p.api.gst_app_src_end_of_stream)(self.p.src) };
        let since = Instant::now();
        let mut result = Ok(());
        while since.elapsed() < STUCK {
            if let Some(d) = self.p.pull(Duration::from_millis(20)) {
                out(d);
            } else if unsafe { (self.p.api.gst_app_sink_is_eos)(self.p.end) } != 0 {
                break;
            } else if let Err(e) = self.p.check() {
                result = Err(e);
                break;
            }
        }
        self.restart();
        result
    }

    /// Forget everything inside, ready for new samples. A new pipeline, since
    /// `decodebin` doesn't connect again to what follows it once stopped.
    fn restart(&mut self) {
        if !std::mem::take(&mut self.fed) {
            return;
        }
        match Self::open(&self.description) {
            Ok(p) => self.p = p,
            Err(e) => tracing::warn!("video: restart: {e}"),
        }
    }
}

/// A decoded picture in NV12.
pub struct Picture {
    pub pts: f64,
    pub data: Vec<u8>,
    pub stride: usize,
    /// Rows in the luma plane (may be padded past the visible height).
    pub rows: usize,
}

pub struct H264(Decoder);

impl H264 {
    pub fn new(_width: u32, _height: u32) -> Result<Self> {
        if !can_decode(api()?, c"video/x-h264") {
            return Err("your system can't decode H.264, install GStreamer's libav plugin".into());
        }
        Decoder::new("video/x-h264,stream-format=byte-stream,alignment=au", "videoconvert ! video/x-raw,format=NV12").map(Self)
    }

    /// Feed one access unit (Annex B); decoded pictures go to `out`.
    pub fn decode(&mut self, au: &[u8], pts: f64, dur: f64, out: &mut Vec<Picture>) -> Result<()> {
        self.0.decode(au, pts, dur, |d| out.extend(picture(d)))
    }

    /// Get the pictures still inside the decoder (end of stream).
    pub fn drain(&mut self, out: &mut Vec<Picture>) -> Result<()> {
        self.0.drain(|d| out.extend(picture(d)))
    }

    pub fn flush(&mut self) {
        self.0.restart();
    }
}

/// GStreamer's own layout for NV12: lines of a multiple of 4 bytes, an even
/// number of rows.
fn picture((pts, data, w, h): Decoded) -> Option<Picture> {
    let (w, h) = (usize::try_from(w).ok()?, usize::try_from(h).ok()?);
    (w > 0 && h > 0).then(|| Picture { pts, data, stride: w.next_multiple_of(4), rows: h.next_multiple_of(2) })
}

pub struct Aac {
    d: Decoder,
    pub rate: u32,
    pub channels: u16,
}

impl Aac {
    /// `config` is the AudioSpecificConfig from the MP4's esds box.
    pub fn new(config: &[u8], rate: u32, channels: u16) -> Result<Self> {
        if !can_decode(api()?, c"audio/mpeg,mpegversion=4,stream-format=raw") {
            return Err("no decoder on this system".into());
        }
        let hex: String = config.iter().map(|b| format!("{b:02x}")).collect();
        let (rate, input) = (rate.max(1), channels.max(1));
        // Surround comes out mixed down to stereo.
        let channels = input.min(2);
        let d = Decoder::new(
            &format!("audio/mpeg,mpegversion=4,stream-format=raw,rate={rate},channels={input},codec_data=(buffer){hex}"),
            &format!("audioconvert ! audioresample ! audio/x-raw,format=F32LE,layout=interleaved,rate={rate},channels={channels}"),
        )?;
        Ok(Self { d, rate, channels })
    }

    /// Decode one AAC frame; interleaved samples go to `out` as (pts, samples).
    pub fn decode(&mut self, frame: &[u8], pts: f64, dur: f64, out: &mut Vec<(f64, Vec<f32>)>) -> Result<()> {
        self.d.decode(frame, pts, dur, |d| out.push(sound(d)))
    }

    pub fn flush(&mut self) {
        self.d.restart();
    }

    pub fn drain(&mut self, out: &mut Vec<(f64, Vec<f32>)>) -> Result<()> {
        self.d.drain(|d| out.push(sound(d)))
    }
}

fn sound((pts, data, ..): Decoded) -> (f64, Vec<f32>) {
    (pts, data.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
}

/// The system's sound output.
pub struct Output {
    p: Pipeline,
    rate: f64,
    channels: usize,
    /// Frames written since the last reset.
    written: u64,
    /// Seconds the device ran with nothing to play: they aren't ours.
    idle: f64,
    running: bool,
}

/// Sound handed over ahead of time.
const AHEAD: f64 = 0.3;

impl Output {
    pub fn new(rate: u32, channels: u16) -> Result<Self> {
        let p = Pipeline::new(
            &format!(
                "appsrc name=src format=time max-bytes=0 caps=\"audio/x-raw,format=F32LE,layout=interleaved,rate={rate},channels={channels}\" \
                 ! audioconvert ! audioresample ! volume name=vol ! autoaudiosink"
            ),
            c"vol",
        )?;
        p.state(STATE_PAUSED)?;
        Ok(Self { p, rate: rate.max(1) as f64, channels: channels.max(1) as usize, written: 0, idle: 0.0, running: false })
    }

    /// The device's clock since the last reset, in seconds.
    fn clock(&self) -> f64 {
        let mut t = 0i64;
        // SAFETY: a live pipeline; `t` stays 0 when it can't tell yet.
        let ok = unsafe { (self.p.api.gst_element_query_position)(self.p.pipe, FORMAT_TIME, &mut t) } != 0;
        if ok { t.max(0) as f64 / SECOND } else { 0.0 }
    }

    fn sent(&self) -> f64 {
        self.written as f64 / self.rate
    }

    /// Frames that can be written now.
    pub fn free(&self) -> Result<u32> {
        Ok(((AHEAD * self.rate) as u32).saturating_sub(self.queued()?))
    }

    /// Frames written but not played yet.
    pub fn queued(&self) -> Result<u32> {
        Ok(((self.sent() - self.played()?) * self.rate).round() as u32)
    }

    /// Write interleaved samples (a whole number of frames).
    pub fn write(&mut self, samples: &[f32]) -> Result<()> {
        let frames = samples.len() / self.channels;
        if frames == 0 {
            return Ok(());
        }
        // Late: what the device played meanwhile was silence.
        let late = self.clock() - self.idle - self.sent();
        if self.running && late > 0.0 {
            self.idle += late + 0.05;
        }
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        self.p.push(&bytes, self.sent() + self.idle, frames as f64 / self.rate)?;
        self.written += frames as u64;
        Ok(())
    }

    /// Seconds played since the last reset.
    pub fn played(&self) -> Result<f64> {
        self.p.check()?;
        Ok((self.clock() - self.idle).clamp(0.0, self.sent()))
    }

    pub fn start(&mut self) -> Result<()> {
        self.running = true;
        self.p.state(STATE_PLAYING)
    }

    pub fn stop(&mut self) -> Result<()> {
        self.running = false;
        self.p.state(STATE_PAUSED)
    }

    /// Drop everything queued and restart the clock at zero.
    pub fn reset(&mut self) -> Result<()> {
        (self.written, self.idle, self.running) = (0, 0.0, false);
        self.p.state(STATE_READY)?;
        self.p.state(STATE_PAUSED)
    }

    pub fn set_volume(&self, v: f32) -> Result<()> {
        let v = CString::new(format!("{:.4}", v.clamp(0.0, 1.0))).map_err(|e| e.to_string())?;
        // SAFETY: a live element and valid strings.
        unsafe { (self.p.api.gst_util_set_object_arg)(self.p.end, c"volume".as_ptr(), v.as_ptr()) };
        Ok(())
    }

    /// Wait until the device wants more data.
    pub fn wait(&self, ms: u32) {
        std::thread::sleep(Duration::from_millis(ms.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AAC-LC, 44.1 kHz, stereo, and one silent frame of it.
    const CONFIG: [u8; 2] = [0x12, 0x10];
    const SILENCE: [u8; 6] = [0x21, 0x10, 0x04, 0x60, 0x8c, 0x1c];

    /// Without GStreamer (a build server) there's nothing to try.
    fn here() -> bool {
        init_thread().is_ok() && can_decode(api().unwrap(), c"audio/mpeg,mpegversion=4,stream-format=raw")
    }

    #[test]
    fn sound_decodes_again_after_a_seek_and_after_the_end() {
        if !here() {
            return;
        }
        let mut aac = Aac::new(&CONFIG, 44100, 2).unwrap();
        for start in [0.0, 40.0, 5.0] {
            let mut out = Vec::new();
            for i in 0..50 {
                let t = 1024.0 / 44100.0;
                aac.decode(&SILENCE, start + i as f64 * t, t, &mut out).unwrap();
            }
            aac.drain(&mut out).unwrap();
            let frames: usize = out.iter().map(|(_, s)| s.len() / 2).sum();
            assert!(frames >= 45 * 1024, "{frames} frames from {start}");
            assert!((out[0].0 - start).abs() < 0.1, "{} instead of {start}", out[0].0);
        }
    }

    #[test]
    fn a_format_nobody_decodes_is_told() {
        if init_thread().is_ok() {
            assert!(!can_decode(api().unwrap(), c"video/x-made-up"));
        }
    }

    #[test]
    fn a_broken_pipeline_is_an_error() {
        if init_thread().is_ok() {
            assert!(Pipeline::new("no-such-element name=src", c"src").is_err());
        }
    }
}
