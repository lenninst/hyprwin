//! Hilo de estado: espectro de lo que suena, qué apps lo producen, volumen y red.
use crate::{platform::win, ui::bar};
use std::{collections::{HashMap, HashSet}, f32::consts::PI, sync::{atomic::{AtomicBool, AtomicU8, Ordering::Relaxed}, Mutex, Once}, time::{Duration, Instant}};
use windows::{core::Interface, Media::Control::*, Win32::{Media::Audio::{Endpoints::*, *}, System::Com::*}};

pub const BANDS: usize = 12;
const N: usize = 1024;

#[derive(Clone, PartialEq, Default, Debug)]
pub struct Source { pub pid: u32, pub name: String, pub icon: isize }
/// Si hay algo que se pueda pausar o reanudar (navegador, Spotify...). Un DAW o un juego no lo permiten.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Media { #[default] None, Playing, Paused }
#[derive(Clone, PartialEq, Default)]
pub struct Status { pub media: Media, pub sources: Vec<Source>, pub titles: Vec<String>, pub volume: u8, pub muted: bool }

static STATUS: Mutex<Status> = Mutex::new(Status { media: Media::None, sources: vec![], titles: vec![], volume: 0, muted: false });
static LEVELS: Mutex<[f32; BANDS]> = Mutex::new([0.0; BANDS]);
static ON: AtomicBool = AtomicBool::new(false);
/// 0 sin red, 1 wifi, 2 cable.
static NET: AtomicU8 = AtomicU8::new(0);

/// Órdenes para el hilo de audio: 1 pausar/reanudar, 2 silenciar.
static ORDER: AtomicU8 = AtomicU8::new(0);
pub fn toggle_play() { ORDER.fetch_or(1, Relaxed); }
pub fn toggle_mute() { ORDER.fetch_or(2, Relaxed); }

pub fn status() -> Status { STATUS.lock().map(|s| s.clone()).unwrap_or_default() }
pub fn levels() -> [f32; BANDS] { LEVELS.lock().map(|l| *l).unwrap_or_default() }
pub fn net() -> u8 { NET.load(Relaxed) }

pub fn enable(on: bool) {
    static START: Once = Once::new();
    ON.store(on, Relaxed);
    if on { START.call_once(|| { std::thread::spawn(run); }) }
}

fn run() {
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
    let mut net_at: Option<Instant> = None;
    loop {
        if !ON.load(Relaxed) { std::thread::sleep(Duration::from_millis(300)); continue }
        if net_at.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            net_at = Some(Instant::now());
            let n = network();
            if NET.swap(n, Relaxed) != n { bar::invalidate() }
        }
        // Vuelve cuando cambia o falla el dispositivo (auriculares, HDMI...).
        if let Err(e) = unsafe { device(&mut net_at) } {
            publish(Status::default());
            if e.code().0 as u32 != 0x8889_0004 && e.code().0 as u32 != 0x8007_0490 { win::log(format!("audio: {e}")) }
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

fn publish(new: Status) {
    let Ok(mut s) = STATUS.lock() else { return };
    if *s != new { *s = new; drop(s); bar::invalidate() }
}

struct Capture { client: IAudioClient, cap: IAudioCaptureClient, channels: usize, float: bool, rate: f32 }
impl Drop for Capture { fn drop(&mut self) { unsafe { let _ = self.client.Stop(); } } }

unsafe fn open(dev: &IMMDevice) -> windows::core::Result<Capture> {
    let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
    let f = client.GetMixFormat()?;
    let fmt = *f;
    let r = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 2_000_000, 0, f, None);
    CoTaskMemFree(Some(f as *const _));
    r?;
    let cap = client.GetService()?;
    client.Start()?;
    Ok(Capture { client, cap, channels: (fmt.nChannels as usize).max(1), float: fmt.wBitsPerSample == 32, rate: fmt.nSamplesPerSec as f32 })
}
unsafe fn read(c: &Capture, out: &mut Vec<f32>) -> windows::core::Result<()> {
    while c.cap.GetNextPacketSize()? > 0 {
        let (mut p, mut n, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
        c.cap.GetBuffer(&mut p, &mut n, &mut flags, None, None)?;
        let len = n as usize * c.channels;
        let mix = |f: &dyn Fn(usize) -> f32, out: &mut Vec<f32>| for i in 0..n as usize {
            out.push((0..c.channels).map(|k| f(i * c.channels + k)).sum::<f32>() / c.channels as f32)
        };
        if p.is_null() || flags & 2 != 0 { out.resize(out.len() + n as usize, 0.0) }
        else if c.float { let s = std::slice::from_raw_parts(p as *const f32, len); mix(&|i| s[i], out) }
        else { let s = std::slice::from_raw_parts(p as *const i16, len); mix(&|i| s[i] as f32 / 32768.0, out) }
        c.cap.ReleaseBuffer(n)?;
    }
    if out.len() > N { out.drain(..out.len() - N); }
    Ok(())
}
unsafe fn device_id(d: &IMMDevice) -> windows::core::Result<String> {
    let p = d.GetId()?;
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const _));
    Ok(s)
}

unsafe fn device(net_at: &mut Option<Instant>) -> windows::core::Result<()> {
    let devs: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let dev = devs.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
    let id = device_id(&dev)?;
    let sessions: IAudioSessionManager2 = dev.Activate(CLSCTX_ALL, None)?;
    let volume: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None)?;
    let mut heard: HashMap<u32, Instant> = HashMap::new();
    let mut names: HashMap<u32, Source> = HashMap::new();
    let (mut titles, mut media) = (vec![], Media::None);
    let mut player = Player::default();
    // Lo último que sonó: en pausa, la isla sigue ahí para poder reanudarlo.
    let mut last: Vec<Source> = vec![];
    let mut ordered: Option<Instant> = None;
    // Solo se captura mientras suena algo: un flujo abierto siempre impediría suspender el equipo.
    let mut capture: Option<Capture> = None;
    let mut samples: Vec<f32> = vec![];
    let mut smooth = [0.0f32; BANDS];
    let mut tick = 0u32;
    while ON.load(Relaxed) && net_at.is_some_and(|t| t.elapsed() < Duration::from_secs(3600)) {
        let order = ORDER.swap(0, Relaxed);
        if order & 2 != 0 { volume.SetMute(!volume.GetMute()?.as_bool(), std::ptr::null())? }
        if order & 1 != 0 { if let Err(e) = player.toggle() { win::log(format!("pausar/reanudar: {e}")) } ordered = Some(Instant::now()) }
        if order != 0 { tick = 0 }
        if tick % 6 == 0 {
            let list = sessions.GetSessionEnumerator()?;
            for i in 0..list.GetCount()? {
                let Ok(s) = list.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                let pid = s.GetProcessId().unwrap_or(0);
                // Nuestra propia captura también cuenta como sesión: ignorarla.
                if pid == 0 || pid == std::process::id() || s.GetState().ok() != Some(AudioSessionStateActive) { continue }
                if s.cast::<IAudioMeterInformation>().and_then(|m| m.GetPeakValue()).unwrap_or(0.0) > 0.0005 { heard.insert(pid, Instant::now()); }
            }
            heard.retain(|_, t| t.elapsed() < Duration::from_secs(3));
            names.retain(|p, _| heard.contains_key(p));
            // Tras pausar o reanudar, la app tarda un momento en decirlo.
            let soon = ordered.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
            if heard.is_empty() && player.paused.is_empty() && !soon { (titles, media) = (vec![], Media::None); player.seen.clear() }
            else if tick % 30 == 0 || soon { (titles, media) = player.scan().unwrap_or_default() }
            let mut sources: Vec<Source> = heard.keys().map(|p| names.entry(*p).or_insert_with(|| {
                let path = win::path_of(*p);
                let file = path.rsplit('\\').next().unwrap_or("").to_string();
                Source { pid: *p, name: file.strip_suffix(".exe").unwrap_or(&file).to_string(), icon: win::file_icon(&path) }
            }).clone()).collect();
            sources.sort_by_key(|s| s.pid);
            if !sources.is_empty() { last = sources.clone() } else if media == Media::Paused || soon { sources = last.clone() }
            publish(Status { media, sources, titles: titles.clone(), volume: (volume.GetMasterVolumeLevelScalar()? * 100.0).round() as u8, muted: volume.GetMute()?.as_bool() });
        }
        if tick % 60 == 59 {
            let n = network();
            if NET.swap(n, Relaxed) != n { bar::invalidate() }
            if device_id(&devs.GetDefaultAudioEndpoint(eRender, eMultimedia)?)? != id { return Ok(()) }
        }
        if heard.is_empty() {
            if capture.take().is_some() { if let Ok(mut l) = LEVELS.lock() { *l = [0.0; BANDS] } bar::invalidate_spectrum() }
            samples.clear();
            smooth = [0.0; BANDS];
        } else if capture.is_none() { capture = Some(open(&dev)?) }
        if let Some(c) = &capture {
            let before = samples.len();
            read(c, &mut samples)?;
            let now = if samples.len() == N { spectrum(&samples, c.rate) } else { [0.0; BANDS] };
            if before == N && samples.iter().all(|x| *x == 0.0) { samples.clear() }
            for (s, n) in smooth.iter_mut().zip(now) { *s = if n > *s { *s + (n - *s) * 0.7 } else { *s * 0.82 + n * 0.18 } }
            if let Ok(mut l) = LEVELS.lock() { *l = smooth }
            bar::invalidate_spectrum();
        }
        tick = tick.wrapping_add(1);
        std::thread::sleep(Duration::from_millis(if capture.is_some() { 33 } else { 60 }));
    }
    Ok(())
}

/// Reproductores que Windows conoce. Solo se ofrece reanudar lo que antes vimos sonar.
#[derive(Default)]
struct Player { seen: HashSet<String>, paused: HashMap<String, Instant> }
type Session = GlobalSystemMediaTransportControlsSession;
type Playback = GlobalSystemMediaTransportControlsSessionPlaybackStatus;
impl Player {
    fn sessions() -> windows::core::Result<Vec<(String, Playback, Session)>> {
        let list = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()?.get()?.GetSessions()?;
        let one = |i| -> windows::core::Result<(String, Playback, Session)> { let s = list.GetAt(i)?; Ok((s.SourceAppUserModelId()?.to_string(), s.GetPlaybackInfo()?.PlaybackStatus()?, s)) };
        Ok((0..list.Size()?).filter_map(|i| one(i).ok()).collect())
    }
    /// Títulos de lo que se reproduce (para acertar con la ventana, p. ej. entre varias de Chrome) y qué se puede hacer.
    fn scan(&mut self) -> windows::core::Result<(Vec<String>, Media)> {
        let all = Self::sessions()?;
        self.paused.retain(|id, _| all.iter().any(|s| s.0 == *id && s.1 == Playback::Paused));
        let (mut titles, mut playing) = (vec![], false);
        for (id, st, s) in all {
            match st {
                Playback::Playing => { playing = true; self.seen.insert(id); }
                Playback::Paused if self.seen.contains(&id) => {
                    if self.paused.entry(id.clone()).or_insert_with(Instant::now).elapsed() > Duration::from_secs(600) { self.seen.remove(&id); self.paused.remove(&id); continue }
                }
                _ => continue,
            }
            let t = s.TryGetMediaPropertiesAsync().and_then(|p| p.get()).and_then(|p| p.Title()).map(|t| t.to_string()).unwrap_or_default();
            if !t.trim().is_empty() { titles.push(t) }
        }
        Ok((titles, if playing { Media::Playing } else if self.paused.is_empty() { Media::None } else { Media::Paused }))
    }
    /// Pausa todo lo que suena; si no suena nada, reanuda lo que quedó en pausa.
    fn toggle(&mut self) -> windows::core::Result<()> {
        let all = Self::sessions()?;
        let playing = all.iter().any(|s| s.1 == Playback::Playing);
        for (id, st, s) in &all {
            if playing && *st == Playback::Playing {
                self.seen.insert(id.clone());
                if !s.TryPauseAsync()?.get()? { s.TryTogglePlayPauseAsync()?.get()?; }
            } else if !playing && *st == Playback::Paused && self.paused.contains_key(id) {
                if !s.TryPlayAsync()?.get()? { s.TryTogglePlayPauseAsync()?.get()?; }
            }
        }
        Ok(())
    }
}

fn network() -> u8 {
    use windows_sys::Win32::NetworkManagement::{IpHelper::*, WiFi::*};
    unsafe {
        let (mut ver, mut h) = (0u32, std::ptr::null_mut());
        let mut wifi = false;
        if WlanOpenHandle(2, std::ptr::null(), &mut ver, &mut h) == 0 {
            let mut l: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
            if WlanEnumInterfaces(h, std::ptr::null(), &mut l) == 0 && !l.is_null() {
                let first = std::ptr::addr_of!((*l).InterfaceInfo) as *const WLAN_INTERFACE_INFO;
                wifi = (0..(*l).dwNumberOfItems as usize).any(|i| (*first.add(i)).isState == wlan_interface_state_connected);
                WlanFreeMemory(l as *const _);
            }
            WlanCloseHandle(h, std::ptr::null());
        }
        if wifi { return 1 }
        let mut c = std::mem::zeroed();
        if GetNetworkConnectivityHint(&mut c) == 0 && c.ConnectivityLevel >= 2 { 2 } else { 0 }
    }
}

/// Energía (0..1) en bandas logarítmicas de 50 Hz a 12 kHz.
fn spectrum(s: &[f32], rate: f32) -> [f32; BANDS] {
    let mut re: Vec<f32> = s.iter().enumerate().map(|(i, x)| x * (0.5 - 0.5 * (2.0 * PI * i as f32 / N as f32).cos())).collect();
    let mut im = vec![0.0; N];
    fft(&mut re, &mut im);
    let edge = |i: usize| 50.0 * (240.0f32).powf(i as f32 / BANDS as f32) * N as f32 / rate;
    std::array::from_fn(|b| {
        let lo = (edge(b) as usize).clamp(1, N / 2 - 1);
        let hi = (edge(b + 1).ceil() as usize).clamp(lo + 1, N / 2);
        let peak = (lo..hi).map(|i| (re[i] * re[i] + im[i] * im[i]).sqrt()).fold(0.0, f32::max) * 4.0 / N as f32;
        // -60 dB..0 dB; los agudos llevan menos energía y se realzan un poco.
        ((20.0 * peak.max(1e-6).log10() + 60.0 + b as f32 * 1.2) / 60.0).clamp(0.0, 1.0)
    })
}
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let bits = n.trailing_zeros();
    for i in 0..n { let j = i.reverse_bits() >> (usize::BITS - bits); if i < j { re.swap(i, j); im.swap(i, j) } }
    let mut len = 2;
    while len <= n {
        for k in 0..len / 2 {
            let (s, c) = (-2.0 * PI * k as f32 / len as f32).sin_cos();
            for i in (k..n).step_by(len) {
                let j = i + len / 2;
                let (x, y) = (re[j] * c - im[j] * s, re[j] * s + im[j] * c);
                (re[j], im[j]) = (re[i] - x, im[i] - y);
                re[i] += x;
                im[i] += y;
            }
        }
        len *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn tone_lands_in_its_band() {
        let tone = |hz: f32| spectrum(&(0..N).map(|i| 0.5 * (2.0 * PI * hz * i as f32 / 48000.0).sin()).collect::<Vec<_>>(), 48000.0);
        let top = |v: [f32; BANDS]| (0..BANDS).max_by(|a, b| v[*a].total_cmp(&v[*b])).unwrap();
        let (low, high) = (tone(200.0), tone(6000.0));
        assert!(top(low) < 5 && top(high) > 8, "{low:?} {high:?}");
        assert!(low[top(low)] > 0.8 && low[BANDS - 1] < 0.4);
        assert_eq!(spectrum(&[0.0; N], 48000.0)[0], 0.0);
    }
}
