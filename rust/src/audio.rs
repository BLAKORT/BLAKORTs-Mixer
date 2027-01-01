//! The sound threads: captures, outputs and the file player. They share only queues and single numbers with the engine.
use crate::config::lock;
use crate::dsp::{AppFx, Fx, MicFx, MusicFx, NoiseFilter, Protect, RATE};
use crate::sys;
use std::collections::VecDeque;
use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use wasapi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::HSTRING;

pub type Res<T> = Result<T, Box<dyn Error>>;
const MS: usize = RATE * 2 / 1000; // samples in a millisecond of stereo

/// One f32 that threads share.
#[derive(Default)]
pub struct Level(AtomicU32);
impl Level {
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed);
    }
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    /// Loudest since the last look; a lost race only drops one 10 ms peak from the meter.
    pub fn peak(&self, samples: &[f32]) {
        self.set(samples.iter().fold(self.get(), |a, s| a.max(s.abs())));
    }
    pub fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Relaxed))
    }
}

/// One sound on its way into one output. It arrives on one device's clock and is read on another's.
pub struct Input {
    queue: Mutex<Queue>,
    prime: usize, // waits for this much before it plays, so uneven delivery never runs it dry (that crackles). 0 = direct
    keep: usize,  // cut back to this ...
    most: usize,  // ... above this, so the delay never grows
    pub gain: Level,
    pub peak: Level,
    recorded: bool, // written to Mic.wav while recording
}

#[derive(Default)]
struct Queue {
    data: VecDeque<f32>,
    primed: bool,
    ended: bool, // nothing more comes: play the rest
    gain: f32,   // of the last sample, to glide from
}

impl Input {
    fn new(prime: usize, keep: usize, most: usize) -> Arc<Self> {
        Arc::new(Self { queue: Default::default(), prime: prime * MS, keep: keep * MS, most: most * MS, gain: Level::default(), peak: Level::default(), recorded: prime == 0 })
    }
    pub fn app() -> Arc<Self> {
        Self::new(30, 30, 150)
    }
    pub fn listen() -> Arc<Self> {
        Self::new(40, 40, 120)
    }
    pub fn file() -> Arc<Self> {
        Self::new(30, 300, 600) // the decoder works ahead
    }
    /// The mic goes straight through: lowest delay for your voice.
    pub fn mic() -> Arc<Self> {
        Self::new(0, 0, usize::MAX / MS)
    }

    fn push(&self, samples: &[f32]) {
        let mut q = lock(&self.queue);
        if q.data.len() < RATE * 2 {
            q.data.extend(samples); // over a second: nobody reads it
        }
    }
    fn len(&self) -> usize {
        lock(&self.queue).data.len()
    }

    /// Adds this input to `out`. What it added is left in `part`.
    fn mix(&self, out: &mut [f32], part: &mut Vec<f32>) {
        part.clear();
        part.resize(out.len(), 0.0);
        let mut q = lock(&self.queue);
        let want = out.len();
        if !q.primed && !q.ended && q.data.len() < self.prime + want && self.prime > 0 {
            return;
        }
        q.primed = true;
        if q.data.len() > self.most.saturating_add(want) {
            let extra = (q.data.len() - self.keep - want) & !1;
            q.data.drain(..extra);
        }
        q.primed = q.data.len() >= want; // ran dry: wait for a new cushion instead of stuttering
        let have = want.min(q.data.len());
        let (from, to) = (q.gain, self.gain.get());
        for ((i, p), s) in part.iter_mut().enumerate().zip(q.data.drain(..have)) {
            *p = s * (from + (to - from) * (i / 2 + 1) as f32 / (want / 2) as f32); // glides: no click when a fader or Mute moves
        }
        q.gain = to;
        drop(q);
        self.peak.peak(part);
        out.iter_mut().zip(part.iter()).for_each(|(o, p)| *o += p);
    }
}

// ---- Outputs ----

fn float_format() -> WaveFormat {
    WaveFormat::new(32, 32, SampleType::Float, RATE, 2, None)
}

type Tap = Arc<Mutex<Option<Sender<Vec<f32>>>>>;

/// One output device with everything that plays to it, on its own thread. Dropping it closes the device.
pub struct Output {
    pub inputs: Arc<Mutex<Vec<Arc<Input>>>>,
    pub tap: Tap, // gets the recorded input while recording
    pub exclusive: bool,
    stop: Arc<AtomicBool>,
    done: Receiver<()>, // closes when the thread has ended
}

pub enum OpenError {
    Busy, // another app has the device for itself
    NoAnswer,
    Other(String),
}

const ANSWER: Duration = Duration::from_secs(4); // some drivers never answer

impl Output {
    /// `lost` is called on the sound thread when the device goes away later.
    pub fn open(id: &str, exclusive: bool, ms: i64, lost: impl FnOnce(String) + Send + 'static) -> Result<Self, OpenError> {
        let (inputs, tap, stop) = (Arc::default(), Tap::default(), Arc::new(AtomicBool::new(false)));
        let (ready, opened) = channel();
        let (guard, done) = channel::<()>();
        let work = (id.to_string(), Arc::clone(&inputs), tap.clone(), stop.clone());
        thread::spawn(move || {
            let _guard = guard;
            let _ = initialize_mta();
            sys::audio_thread();
            let (id, inputs, tap, stop) = work;
            match Player::open(&id, exclusive, ms) {
                Err(e) => _ = ready.send(Err(e)),
                Ok(player) => {
                    if ready.send(Ok(player.exclusive)).is_err() {
                        return; // answered too late
                    }
                    if let Err(e) = player.run(&inputs, &tap, &stop) {
                        lost(e.to_string());
                    }
                }
            }
        });
        match opened.recv_timeout(ANSWER) {
            Ok(Ok(exclusive)) => Ok(Self { inputs, tap, exclusive, stop, done }),
            Ok(Err(e)) if in_use(e.as_ref()) => Err(OpenError::Busy),
            Ok(Err(e)) => Err(OpenError::Other(e.to_string())),
            Err(_) => Err(OpenError::NoAnswer),
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        let _ = self.done.recv_timeout(ANSWER); // the device must be free before it is opened again
    }
}

fn in_use(e: &(dyn Error + Send + Sync + 'static)) -> bool {
    matches!(e.downcast_ref(), Some(WasapiError::Windows(e)) if e.code().0 as u32 == 0x8889_000A) // AUDCLNT_E_DEVICE_IN_USE
}

struct Player {
    client: AudioClient,
    render: AudioRenderClient,
    event: Handle,
    format: WaveFormat,
    exclusive: bool,
}

type Sent<T> = Result<T, Box<dyn Error + Send + Sync>>;

impl Player {
    /// Exclusive skips the Windows mixer, so Discord's full-screen share does not pick up your voice a second time.
    fn open(id: &str, exclusive: bool, ms: i64) -> Sent<Self> {
        let device = DeviceEnumerator::new()?.get_device(id)?;
        if exclusive {
            match Self::exclusive(&device, ms) {
                Ok(player) => return Ok(player),
                Err(e) if in_use(e.as_ref()) => return Err(e),
                Err(e) => crate::config::info(&format!("CABLE Input exclusive mode refused, using shared: {e}")),
            }
        }
        let mut client = device.get_iaudioclient()?;
        client.initialize_client(&float_format(), Direction::Render, StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: ms * 10_000 }, None)?;
        Self::ready(client, float_format(), false)
    }

    fn exclusive(device: &Device, ms: i64) -> Sent<Self> {
        let mut client = device.get_iaudioclient()?;
        let format = [(32, 32, SampleType::Float), (32, 32, SampleType::Int), (32, 24, SampleType::Int), (24, 24, SampleType::Int), (16, 16, SampleType::Int)]
            .into_iter()
            .find_map(|(store, valid, kind)| client.is_supported_exclusive_with_quirks(&WaveFormat::new(store, valid, kind, RATE, 2, None)).ok())
            .ok_or("no 48 kHz stereo format is accepted")?;
        let period_hns = client.calculate_aligned_period_near(ms * 10_000, Some(128), &format)?;
        client.initialize_client(&format, Direction::Render, StreamMode::EventsExclusive { period_hns }, None)?;
        Self::ready(client, format, true)
    }

    fn ready(client: AudioClient, format: WaveFormat, exclusive: bool) -> Sent<Self> {
        Ok(Self { event: client.set_get_eventhandle()?, render: client.get_audiorenderclient()?, client, format, exclusive })
    }

    fn run(&self, inputs: &Mutex<Vec<Arc<Input>>>, tap: &Mutex<Option<Sender<Vec<f32>>>>, stop: &AtomicBool) -> Res<()> {
        let float = matches!(self.format.get_subformat()?, SampleType::Float);
        let bits = self.format.get_bitspersample();
        let mut protect = Protect::new();
        let (mut mix, mut part, mut bytes, mut started) = (vec![], vec![], vec![], false);
        while !stop.load(Relaxed) {
            let frames = self.client.get_available_space_in_frames()? as usize;
            if frames > 0 {
                mix.clear();
                mix.resize(frames * 2, 0f32);
                let mut voice = None;
                for input in lock(inputs).iter() {
                    input.mix(&mut mix, &mut part);
                    if input.recorded {
                        voice = Some(part.clone());
                    }
                }
                if let Some(file) = &*lock(tap) {
                    let _ = file.send(voice.unwrap_or_else(|| vec![0.0; mix.len()])); // written on its own thread
                }
                protect.run(&mut mix); // boosted strips must not clip harshly in Discord
                bytes.clear();
                for &s in &mix {
                    match (float, bits) {
                        (true, _) => bytes.extend(s.to_le_bytes()),
                        (_, 16) => bytes.extend(((s * 32_767.0) as i16).to_le_bytes()),
                        (_, 24) => bytes.extend(&((s * 8_388_607.0) as i32).to_le_bytes()[..3]),
                        _ => bytes.extend(((s as f64 * 2_147_483_392.0) as i32).to_le_bytes()),
                    }
                }
                self.render.write_to_device(&bytes, None)?;
            }
            if !started {
                self.client.start_stream()?;
                started = true;
            }
            let _ = self.event.wait_for_event(200);
        }
        self.client.stop_stream()?;
        Ok(())
    }
}

// ---- Captures ----

#[derive(Clone)]
pub enum Source {
    App(u32),         // a process and its helpers
    Mic(String),      // device id
    Loopback(String), // everything an output plays
}

/// Runs until it is dropped. The thread ends by itself shortly after.
pub struct Capture {
    stop: Arc<AtomicBool>,
    pub failed: Arc<Mutex<Option<String>>>,
    done: Receiver<()>,
}

impl Capture {
    pub fn start(source: Source, mut sink: impl FnMut(&[f32]) -> Res<()> + Send + 'static) -> Self {
        let (stop, failed) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(None)));
        let (guard, done) = channel::<()>();
        let made = Self { stop: stop.clone(), failed: failed.clone(), done };
        thread::spawn(move || {
            let _guard = guard;
            let _ = initialize_mta();
            sys::audio_thread();
            if let Err(e) = capture(source, &stop, &mut sink) {
                *lock(&failed) = Some(e.to_string());
            }
            drop(sink); // before `done`: a recording is complete then
        });
        made
    }

    pub fn finish(self) {
        self.stop.store(true, Relaxed);
        let _ = self.done.recv_timeout(ANSWER);
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

fn capture(source: Source, stop: &AtomicBool, sink: &mut dyn FnMut(&[f32]) -> Res<()>) -> Res<()> {
    let mut client = match &source {
        Source::App(pid) => AudioClient::new_application_loopback_client(*pid, true)?,
        Source::Mic(id) | Source::Loopback(id) => DeviceEnumerator::new()?.get_device(id)?.get_iaudioclient()?,
    };
    client.initialize_client(&float_format(), Direction::Capture, StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 200_000 }, None)?;
    let event = client.set_get_eventhandle()?;
    let packets = client.get_audiocaptureclient()?;
    let (mut bytes, mut samples) = (VecDeque::new(), vec![]);
    let mut last = Instant::now();
    client.start_stream()?;
    while !stop.load(Relaxed) {
        let _ = event.wait_for_event(200); // a silent app sends nothing: just wait again
        while packets.get_next_packet_size()?.unwrap_or(0) > 0 && !stop.load(Relaxed) {
            packets.read_from_device_to_deque(&mut bytes)?; // zeros when Windows says "silent"
            samples.clear();
            samples.extend(bytes.make_contiguous().chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
            bytes.clear();
            sink(&samples)?;
            last = Instant::now();
        }
        // A mic always sends something, also in a silent room. Some drivers stop without an error when another app changes the mic.
        if matches!(source, Source::Mic(_)) && last.elapsed() > ANSWER {
            return Err("the microphone stopped sending sound".into());
        }
    }
    Ok(())
}

/// What the mic's capture thread needs to know.
#[derive(Default)]
pub struct MicControl {
    pub knobs: Mutex<(Option<f32>, Fx)>, // noise removal (None = off), effects
    pub gain: Level,
    pub peak: Level,
    pub raw: Level, // before any effect, for the setup check
    pub talk: Level, // like peak, but only your voice, for auto-duck; 0 while muted
    pub listening: AtomicBool,
}

/// The mic's whole chain: noise removal, effects, fader; then to the mix and, while you Listen, to your headset.
pub fn mic(device: String, control: Arc<MicControl>, mix: Arc<Input>, ears: Arc<Input>) -> Capture {
    let (mut filter, mut fx, mut voice, mut was) = (NoiseFilter::new(), MicFx::new(), vec![], 0f32);
    Capture::start(Source::Mic(device), move |samples| {
        if mix.len() > 80 * MS {
            return Ok(()); // clocks of different devices drift apart: drop a packet instead of letting the delay grow
        }
        control.raw.peak(samples);
        let (noise, knobs) = *lock(&control.knobs);
        voice.clear();
        match noise {
            Some(strength) => filter.run(samples, strength, &mut voice),
            None => voice.extend_from_slice(samples),
        }
        fx.run(&mut voice, knobs);
        let gain = control.gain.get();
        let n = voice.len().max(1) as f32;
        voice.iter_mut().enumerate().for_each(|(i, v)| *v *= was + (gain - was) * (i as f32 / n));
        was = gain;
        control.peak.peak(&voice);
        if noise.is_none() || filter.hears_voice() {
            control.talk.peak(&voice);
        }
        mix.push(&voice);
        if control.listening.load(Relaxed) {
            ears.push(&voice);
        }
        Ok(())
    })
}

/// The volume an app gets in Windows while its FX are on: you no longer hear the app itself, only the mixer's copy
/// with the effects. The copy is made loud again; nothing is lost, Windows mixes in 32-bit float.
pub const QUIET: f32 = 0.001;

/// An app's sound on its way to the mic mix, the stream mix and, with FX, your headset.
#[derive(Clone)]
pub struct AppSound {
    pub mix: Arc<Input>,
    pub stream: Arc<Input>,
    pub ears: Arc<Input>,
    pub fx: Arc<Mutex<MusicFx>>,
    pub quiet: Arc<AtomicBool>, // Windows has it at QUIET now
}

impl AppSound {
    pub fn new() -> Self {
        Self { mix: Input::app(), stream: Input::app(), ears: Input::app(), fx: Arc::default(), quiet: Arc::default() }
    }

    fn take(&self, samples: &[f32], fx: &mut Option<AppFx>, copy: &mut Vec<f32>) {
        let knobs = *lock(&self.fx);
        if !knobs.on {
            *fx = None; // no old echo when it is turned on again
            self.mix.push(samples);
            self.stream.push(samples);
            return;
        }
        let quiet = self.quiet.load(Relaxed);
        // Louder than a quiet app can be: the new volume has not arrived yet, or someone moved it in Windows. Never boost that.
        let loud = samples.iter().any(|s| s.abs() > 4.0 * QUIET);
        let boost = if quiet && !loud { 1.0 / QUIET } else { 1.0 };
        copy.clear();
        copy.extend(samples.iter().map(|s| s * boost));
        self.stream.push(copy);
        fx.get_or_insert_with(AppFx::new).run(copy, knobs);
        self.mix.push(copy);
        if quiet {
            self.ears.push(copy);
        }
    }
}

pub fn app(pid: u32, to: AppSound) -> Capture {
    let (mut fx, mut copy) = (None, vec![]);
    Capture::start(Source::App(pid), move |samples| {
        to.take(samples, &mut fx, &mut copy);
        Ok(())
    })
}

/// Discord's own sound (your friends' voices), for auto-duck. Windows' meter also moves with other apps' sound.
pub fn voices(pid: u32, peak: Arc<Level>) -> Capture {
    Capture::start(Source::App(pid), move |samples| {
        peak.peak(samples);
        Ok(())
    })
}

// ---- Files ----

/// Plays files mixed together (all tracks of a recording) into the outputs it was given.
pub struct Playing {
    pub ears: Arc<Input>,
    pub mix: Arc<Input>,
    pub stream: Arc<Input>,
    stop: Arc<AtomicBool>,
    failed: Arc<Mutex<Option<String>>>,
}

impl Playing {
    pub fn start(files: Vec<PathBuf>) -> Self {
        let made = Self { ears: Input::file(), mix: Input::file(), stream: Input::file(), stop: Arc::default(), failed: Arc::default() };
        let (outputs, stop, failed) = ([made.ears.clone(), made.mix.clone(), made.stream.clone()], made.stop.clone(), made.failed.clone());
        thread::spawn(move || {
            let _ = initialize_mta();
            let work = || -> Res<()> {
                let mut readers = files.iter().map(|f| Decoder::open(f)).collect::<Res<Vec<_>>>()?;
                loop {
                    // 20 ms from every file; it ends when the longest has
                    let mut block = vec![0f32; 20 * MS];
                    let most = readers.iter_mut().map(|r| r.add_to(&mut block)).collect::<Res<Vec<_>>>()?.into_iter().max().unwrap_or(0);
                    if most == 0 {
                        return Ok(());
                    }
                    outputs.iter().for_each(|o| o.push(&block[..most]));
                    while outputs[0].len() > 300 * MS {
                        if stop.load(Relaxed) {
                            return Ok(());
                        }
                        thread::sleep(Duration::from_millis(20));
                    }
                }
            };
            if let Err(e) = work() {
                *lock(&failed) = Some(e.to_string());
            }
            outputs.iter().for_each(|o| lock(&o.queue).ended = true);
        });
        made
    }

    /// None while it plays, then how it ended.
    pub fn ended(&self) -> Option<Result<(), String>> {
        let (q, sent) = (lock(&self.ears.queue), self.mix.len() == 0);
        (q.ended && q.data.is_empty() && sent).then(|| lock(&self.failed).take().map_or(Ok(()), Err))
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// Any file Windows can decode (wav, mp3, m4a, flac, ...), as 48 kHz stereo.
struct Decoder {
    reader: IMFSourceReader,
    left: VecDeque<f32>,
    ended: bool,
}

impl Decoder {
    fn open(file: &Path) -> Res<Self> {
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?; // counted by Windows; the app keeps it until it ends
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(file), None)?;
            let audio = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?; // cover pictures
            reader.SetStreamSelection(audio, true)?;
            let wanted = MFCreateMediaType()?;
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            wanted.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            wanted.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            wanted.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
            wanted.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
            wanted.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 8)?;
            wanted.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE as u32 * 8)?;
            reader.SetCurrentMediaType(audio, None, &wanted)?;
            Ok(Self { reader, left: VecDeque::new(), ended: false })
        }
    }

    /// Adds the next samples to `block`; returns how many there were.
    fn add_to(&mut self, block: &mut [f32]) -> Res<usize> {
        while self.left.len() < block.len() && !self.ended {
            unsafe {
                let (mut flags, mut sample) = (0, None);
                self.reader.ReadSample(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, 0, None, Some(&mut flags), None, Some(&mut sample))?;
                self.ended = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
                let Some(sample) = sample else { continue };
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut data, mut size) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut size))?;
                self.left.extend(std::slice::from_raw_parts(data, size as usize).chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
                buffer.Unlock()?;
            }
        }
        let n = self.left.len().min(block.len());
        block.iter_mut().zip(self.left.drain(..n)).for_each(|(b, s)| *b += s);
        Ok(n)
    }
}

/// A 32-bit float stereo WAV. The sizes in its header are written every 5 s, so a crash keeps the rest, and when it is dropped.
pub struct Wav {
    file: BufWriter<File>,
    size: u64,
    saved: u64, // the size in the header
}

impl Wav {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        let mut file = BufWriter::with_capacity(1 << 16, File::create(path)?);
        file.write_all(&Self::header(0))?;
        Ok(Self { file, size: 0, saved: 0 })
    }

    fn header(size: u32) -> Vec<u8> {
        let mut h = b"RIFF".to_vec();
        h.extend((size + 50).to_le_bytes());
        h.extend(b"WAVEfmt \x12\0\0\0\x03\0\x02\0"); // float, stereo
        h.extend((RATE as u32).to_le_bytes());
        h.extend((RATE as u32 * 8).to_le_bytes());
        h.extend(b"\x08\0\x20\0\0\0fact\x04\0\0\0");
        h.extend((size / 8).to_le_bytes());
        h.extend(b"data");
        h.extend(size.to_le_bytes());
        h
    }

    pub fn write(&mut self, samples: &[f32]) -> Res<()> {
        if self.size + samples.len() as u64 * 4 > u32::MAX as u64 - 100 {
            return Err("the file reached 4 GB, the most a WAV can hold".into());
        }
        for s in samples {
            self.file.write_all(&s.to_le_bytes())?;
        }
        self.size += samples.len() as u64 * 4;
        if self.size - self.saved >= RATE as u64 * 8 * 5 {
            self.save_header()?;
        }
        Ok(())
    }

    fn save_header(&mut self) -> std::io::Result<()> {
        self.file.rewind()?;
        self.file.write_all(&Self::header(self.size as u32))?;
        self.file.seek(SeekFrom::End(0))?; // also writes what is still in memory
        self.saved = self.size;
        Ok(())
    }
}

impl Drop for Wav {
    fn drop(&mut self) {
        if let Err(e) = self.save_header() {
            crate::config::error(&format!("Closing the recording failed: {e}"));
        }
    }
}

/// Music\Audio Mixer\<date time>\ gets "Everything I hear.wav" (loopback of the output) and "Mic.wav" (as sent to Discord).
pub struct Recording {
    pub folder: PathBuf,
    hear: Option<Capture>,
    tap: Tap,
    mic: Option<thread::JoinHandle<()>>,
}

impl Recording {
    /// `broke` is called on a sound thread when it cannot go on: disk full, or 4 GB (about 3 hours).
    pub fn start(folder: PathBuf, output: &str, tap: Tap, broke: impl Fn(String) + Send + Clone + 'static) -> Res<Self> {
        std::fs::create_dir_all(&folder)?;
        let (mut hear, mut mic) = (Wav::create(&folder.join("Everything I hear.wav"))?, Wav::create(&folder.join("Mic.wav"))?);
        let (send, receive) = channel::<Vec<f32>>();
        let mic_broke = broke.clone();
        let writer = thread::spawn(move || {
            for block in receive {
                if let Err(e) = mic.write(&block) {
                    return mic_broke(e.to_string());
                }
            }
        });
        let capture = Capture::start(Source::Loopback(output.into()), move |samples| hear.write(samples).inspect_err(|e| broke(e.to_string())));
        *lock(&tap) = Some(send);
        Ok(Self { folder, hear: Some(capture), tap, mic: Some(writer) })
    }

    pub fn failed(&self) -> Option<String> {
        self.hear.as_ref().and_then(|h| lock(&h.failed).clone())
    }
}

/// Both files are complete when this returns.
impl Drop for Recording {
    fn drop(&mut self) {
        *lock(&self.tap) = None; // the writer ends when it has written the rest
        if let Some(hear) = self.hear.take() {
            hear.finish();
        }
        let _ = self.mic.take().map(|m| m.join());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(input: &Input, ms: usize) -> Vec<f32> {
        let (mut out, mut part) = (vec![0.0; ms * MS], vec![]);
        input.mix(&mut out, &mut part);
        out
    }

    /// CABLE Input to CABLE Output is a real output and a real microphone in one: the tone goes through the whole mic chain.
    #[test]
    #[ignore = "needs VB-CABLE, and no mixer running"]
    fn the_mic_chain_on_a_real_device() {
        let _ = initialize_mta();
        let find = |d, name| {
            let all = DeviceEnumerator::new().unwrap().get_device_collection(d).unwrap();
            all.into_iter().flatten().find(|d| d.get_friendlyname().unwrap().starts_with(name)).unwrap().get_id().unwrap()
        };
        let cable = Output::open(&find(Direction::Render, "CABLE Input"), true, 20, |e| panic!("{e}")).unwrap_or_else(|_| panic!("CABLE Input is in use"));
        let tone = Input::file();
        tone.gain.set(1.0);
        let samples: Vec<f32> = (0..RATE * 2).map(|i| 0.01 * ((i / 2) as f32 * std::f32::consts::TAU / 100.0).sin()).collect(); // 480 Hz
        tone.push(&samples[..500 * MS]);
        lock(&cable.inputs).push(tone.clone());

        let control = Arc::new(MicControl::default());
        control.gain.set(2.0);
        control.listening.store(true, Relaxed);
        let (mix, ears) = (Input::mic(), Input::listen());
        (mix.gain.set(1.0), ears.gain.set(0.5));
        let capture = mic(find(Direction::Capture, "CABLE Output"), control.clone(), mix.clone(), ears.clone());
        let (mut to_mix, mut to_ears, mut part) = (vec![], vec![], vec![]);
        for _ in 0..80 {
            thread::sleep(Duration::from_millis(10));
            for (input, heard) in [(&mix, &mut to_mix), (&ears, &mut to_ears)] {
                let mut block = vec![0.0; input.len().min(10 * MS)];
                input.mix(&mut block, &mut part);
                heard.extend(block);
            }
        }
        assert!(lock(&capture.failed).is_none());
        let peak = |s: &[f32]| s.iter().fold(0f32, |a, s| a.max(s.abs()));
        let (raw, mix, ears) = (control.raw.take(), peak(&to_mix), peak(&to_ears));
        assert!((raw - 0.01).abs() < 0.001 && (mix - 0.02).abs() < 0.002 && (ears - 0.01).abs() < 0.001, "raw {raw}, mix {mix}, headset {ears}");
    }

    /// Not a check by itself: writes what apps hear from the mixer to the file in MIXER_RECORD for 24 s,
    /// or what an output plays, when MIXER_FROM holds the start of its name.
    #[test]
    #[ignore = "needs VB-CABLE and a running mixer"]
    fn record_cable_output() {
        let _ = initialize_mta();
        let output = std::env::var("MIXER_FROM");
        let (direction, name) = output.as_ref().map_or((Direction::Capture, "CABLE Output"), |n| (Direction::Render, n));
        let all = DeviceEnumerator::new().unwrap().get_device_collection(direction).unwrap();
        let id = all.into_iter().flatten().find(|d| d.get_friendlyname().unwrap().starts_with(name)).unwrap().get_id().unwrap();
        let source = if output.is_ok() { Source::Loopback(id) } else { Source::Mic(id) };
        let mut file = Wav::create(std::path::Path::new(&std::env::var("MIXER_RECORD").unwrap())).unwrap();
        let capture = Capture::start(source, move |samples| file.write(samples));
        thread::sleep(std::time::Duration::from_secs(24));
        assert!(lock(&capture.failed).is_none());
        capture.finish();
    }

    #[test]
    fn with_fx_an_app_is_made_loud_again_but_never_too_loud() {
        let (to, mut fx, mut copy) = (AppSound::new(), None, vec![]);
        let mut play = |level: f32, on: bool, quiet: bool| {
            *lock(&to.fx) = MusicFx { on, ..Default::default() };
            to.quiet.store(quiet, Relaxed);
            to.take(&[level; 96], &mut fx, &mut copy);
            [&to.mix, &to.stream, &to.ears].map(|i| lock(&i.queue).data.drain(..).next_back())
        };
        let near = |got: [Option<f32>; 3], want: [Option<f32>; 3]| {
            assert!(got.iter().zip(want).all(|(g, w)| g.is_some() == w.is_some() && (g.unwrap_or(0.0) - w.unwrap_or(0.0)).abs() < 1e-3), "{got:?}, not {want:?}");
        };
        near(play(0.5, false, false), [Some(0.5), Some(0.5), None]);
        near(play(0.5, true, false), [Some(0.5), Some(0.5), None]);
        near(play(0.5 * QUIET, true, true), [Some(0.5); 3]);
        near(play(0.5, true, true), [Some(0.5); 3]); // Windows has not turned it down yet: not 500
    }

    #[test]
    fn the_cushion_waits_plays_and_trims_like_the_original() {
        let input = Input::listen();
        input.gain.set(1.0);
        let feed = |ms: usize| input.push(&vec![1.0; ms * MS]);
        feed(20);
        assert_eq!(read(&input, 10)[0], 0.0, "plays before the cushion is filled");
        feed(40);
        assert!(read(&input, 10)[0] > 0.0, "does not play once filled");
        assert_eq!(read(&input, 10)[0], 1.0);
        feed(300);
        read(&input, 10);
        assert!(input.len() <= 60 * MS, "does not trim a growing delay");
        read(&input, 50);
        assert_eq!(read(&input, 10)[0], 0.0, "ran dry: waits for a new cushion");
        feed(15);
        lock(&input.queue).ended = true;
        assert_eq!(read(&input, 10)[0], 1.0, "a sound shorter than the cushion still plays");
    }

    #[test]
    fn files_are_decoded_to_48_khz_stereo() {
        let _ = initialize_mta();
        let folder = std::env::temp_dir();
        // 1 s of a 440 Hz tone in mono at 44.1 kHz and 16 bits, as most sound files on the web are
        let path = folder.join(format!("mixer-tone-{}.wav", std::process::id()));
        let tone: Vec<u8> = (0..44_100).flat_map(|i| (((i as f32 * 440.0 * std::f32::consts::TAU / 44_100.0).sin() * 16_384.0) as i16).to_le_bytes()).collect();
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + tone.len() as u32).to_le_bytes());
        wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x44\xAC\0\0\x88\x58\x01\0\x02\0\x10\0data");
        wav.extend((tone.len() as u32).to_le_bytes());
        wav.extend(tone);
        std::fs::write(&path, wav).unwrap();
        let all = decode(&path);
        assert!((all.len() as i64 - 96_000).abs() < 2_000, "length {}", all.len());
        let middle = &all[20_000..70_000];
        assert!(middle.chunks_exact(2).all(|p| (p[0] - p[1]).abs() < 1e-4), "both sides the same");
        let peak = middle.iter().fold(0f32, |a, s| a.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.01, "loudness changed: {peak}");
        let crossings = middle.chunks_exact(2).map(|p| p[0]).collect::<Vec<_>>().windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((228..=230).contains(&crossings), "pitch changed: {crossings}");

        // our own recordings, written and read back
        let mut own = Wav::create(&path).unwrap();
        own.write(&all).unwrap();
        drop(own);
        assert!(decode(&path) == all);

        // a crash while recording: never closed, but all except the last seconds plays
        let mut cut = Wav::create(&path).unwrap();
        (0..12).for_each(|_| cut.write(&[0.25; RATE * 2]).unwrap());
        std::mem::forget(cut);
        let left = path.with_extension("left.wav"); // the first one is still open here
        std::fs::copy(&path, &left).unwrap();
        assert!(decode(&left) == [0.25; RATE * 2 * 10]);
        std::fs::remove_file(left).unwrap();
        let _ = std::fs::remove_file(path);
    }

    fn decode(path: &Path) -> Vec<f32> {
        let (mut decoder, mut all) = (Decoder::open(path).unwrap(), vec![]);
        loop {
            let mut block = vec![0.0; 960];
            let n = decoder.add_to(&mut block).unwrap();
            if n == 0 {
                return all;
            }
            all.extend(&block[..n]);
        }
    }
}
