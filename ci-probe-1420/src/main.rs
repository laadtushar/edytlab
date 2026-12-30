//! THROWAWAY #1420 prototype. Modes:
//! - `reopen N`: N separate opens; each plays the calibration's 5 sweeps (2 s settle) and
//!   captures them on the microphone AND on a WASAPI loopback of the output device.
//!   Prints each open's mic latency, loopback latency and their difference (app clock model).
//! - `persist`: one open for ~215 s; sweep groups at 0..200 s with long silences between;
//!   all three streams paused for 5 s at 100 s and resumed (IAudioClient Stop/Start).
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use recorder::latency::{locate_all, sweep, Envelope};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const GROUP: [f64; 5] = [0.00, 0.45, 0.95, 1.50, 2.10];

struct Cap {
    env: [Arc<Envelope>; 2],
    store: Arc<Vec<AtomicU32>>,
    filled: Arc<AtomicUsize>,
    sr: u32,
    err: Arc<AtomicBool>,
}

fn build_input(dev: &cpal::Device, cfg: cpal::SupportedStreamConfig, secs: f64, seg: Arc<AtomicUsize>, ns: impl Fn() -> i64 + Send + 'static) -> (cpal::Stream, Cap) {
    let sr = cfg.sample_rate() as u32;
    let ch = cfg.channels() as usize;
    let len = (secs * sr as f64) as usize;
    let env = [Arc::new(Envelope::new(sr)), Arc::new(Envelope::new(sr))];
    let store: Arc<Vec<AtomicU32>> = Arc::new((0..len).map(|_| AtomicU32::new(0)).collect());
    let filled = Arc::new(AtomicUsize::new(0));
    let err = Arc::new(AtomicBool::new(false));
    let (e2, s2, f2, r2) = (env.clone(), store.clone(), filled.clone(), err.clone());
    let mut frames = 0u64;
    let stream = dev.build_input_stream(cfg.config(), move |data: &[f32], _: &cpal::InputCallbackInfo| {
        let n = data.len() / ch;
        frames += n as u64;
        e2[seg.load(Ordering::Relaxed)].observe(ns(), frames);
        let have = f2.load(Ordering::Relaxed);
        let m = n.min(len - have);
        for i in 0..m {
            let v: f32 = data[i * ch..(i + 1) * ch].iter().sum::<f32>() / ch as f32;
            s2[have + i].store(v.to_bits(), Ordering::Relaxed);
        }
        f2.store(have + m, Ordering::Release);
    }, move |e| { eprintln!("input error: {e}"); r2.store(true, Ordering::Relaxed) }, None).expect("input stream");
    (stream, Cap { env, store, filled, sr, err })
}

fn hits(cap: &Cap, max: usize) -> Vec<f64> {
    let n = cap.filled.load(Ordering::Acquire);
    let mono: Vec<f32> = (0..n).map(|i| f32::from_bits(cap.store[i].load(Ordering::Relaxed))).collect();
    let mut p: Vec<f64> = locate_all(&sweep(cap.sr), &mono, cap.sr, max).iter().map(|h| h.position / cap.sr as f64).collect();
    p.sort_by(|a, b| a.partial_cmp(b).unwrap());
    p
}

/// Latency of each found sweep (ms) against the nearest scheduled start, for segment `s`.
fn lat(pos: &[f64], starts: &[f64], p0: Option<i64>, c0: Option<i64>) -> Vec<(f64, f64)> {
    let (Some(p0), Some(c0)) = (p0, c0) else { return vec![] };
    let sk = (p0 - c0) as f64 * 1e-9;
    pos.iter().filter_map(|p| {
        let best = starts.iter().map(|s| (*s, p - s - sk)).filter(|(_, l)| *l > -0.05 && *l < 0.8)
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())?;
        Some((best.0, (best.1 * 1e6).round() / 1e3))
    }).collect()
}

fn session(out_dev: &cpal::Device, in_dev: &cpal::Device, starts: &[f64], total: f64, pause: Option<(f64, f64)>, with_loop: bool) -> String {
    let out_sc = out_dev.default_output_config().unwrap();
    let in_sc = in_dev.default_input_config().unwrap();
    let (osr, och) = (out_sc.sample_rate() as u32, out_sc.channels() as usize);
    let sw = sweep(osr);
    let mut mono = vec![0f32; ((total + 1.0) * osr as f64) as usize];
    for s in starts { let at = (s * osr as f64).round() as usize; for (i, v) in sw.iter().enumerate() { mono[at + i] = *v * 0.5; } }
    let monitor: Arc<Vec<f32>> = Arc::new(mono);
    let epoch = Instant::now();
    let ns = move || epoch.elapsed().as_nanos() as i64;
    let seg = Arc::new(AtomicUsize::new(0));
    let out_env = [Arc::new(Envelope::new(osr)), Arc::new(Envelope::new(osr))];
    let oerr = Arc::new(AtomicBool::new(false));
    let output = {
        let (env, m, seg, oe) = (out_env.clone(), monitor.clone(), seg.clone(), oerr.clone());
        let mut cursor = 0usize;
        out_dev.build_output_stream(out_sc.config(), move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
            env[seg.load(Ordering::Relaxed)].observe(ns(), cursor as u64);
            let n = data.len() / och;
            for i in 0..n { let v = m.get(cursor + i).copied().unwrap_or(0.0); for c in 0..och { data[i * och + c] = v; } }
            cursor += n;
        }, move |e| { eprintln!("output error: {e}"); oe.store(true, Ordering::Relaxed) }, None).expect("output stream")
    };
    let (mic_s, mic) = build_input(in_dev, in_sc, total + 1.0, seg.clone(), ns);
    let lp = if with_loop { Some(build_input(out_dev, out_sc.clone(), total + 1.0, seg.clone(), ns)) } else { None };
    mic_s.play().unwrap();
    if let Some((s, _)) = &lp { s.play().unwrap(); }
    output.play().unwrap();
    let t0 = Instant::now();
    if let Some((at, len)) = pause {
        while t0.elapsed().as_secs_f64() < at { std::thread::sleep(Duration::from_millis(20)); }
        output.pause().unwrap(); mic_s.pause().unwrap(); if let Some((s, _)) = &lp { s.pause().unwrap(); }
        std::thread::sleep(Duration::from_secs_f64(len));
        seg.store(1, Ordering::Relaxed);
        mic_s.play().unwrap(); if let Some((s, _)) = &lp { s.play().unwrap(); } output.play().unwrap();
    }
    let wall = total + pause.map(|p| p.1).unwrap_or(0.0) + 0.6;
    while t0.elapsed().as_secs_f64() < wall { std::thread::sleep(Duration::from_millis(20)); }
    drop(output); drop(mic_s);
    let lp = lp.map(|(s, c)| { drop(s); c });
    let max = starts.len() * 2;
    let mic_pos = hits(&mic, max);
    let segs = if pause.is_some() { 2 } else { 1 };
    let mut out = String::new();
    for s in 0..segs {
        // Segment 1 sweeps are those scheduled after the pause point (in monitor seconds).
        let in_seg = |st: f64| match pause { Some((at, _)) => if s == 0 { st < at - 1.0 } else { st > at + 1.0 }, None => true };
        let st: Vec<f64> = starts.iter().copied().filter(|x| in_seg(*x)).collect();
        let lm = lat(&mic_pos, &st, out_env[s].origin_ns(), mic.env[s].origin_ns());
        let ll = lp.as_ref().map(|c| lat(&hits(c, max), &st, out_env[s].origin_ns(), c.env[s].origin_ns())).unwrap_or_default();
        let diff: Vec<f64> = lm.iter().filter_map(|(s0, m)| ll.iter().find(|(s1, _)| (s1 - s0).abs() < 1e-6).map(|(_, l)| ((m - l) * 1e3).round() / 1e3)).collect();
        out += &format!("{{\"seg\":{},\"scheduled\":{},\"mic_found\":{},\"mic_ms\":{:?},\"loop_ms\":{:?},\"mic_minus_loop_ms\":{:?},\"lost\":{},\"err\":{}}}\n",
            s, st.len(), lm.len(), lm.iter().map(|x| x.1).collect::<Vec<_>>(), ll.iter().map(|x| x.1).collect::<Vec<_>>(), diff,
            out_env[s].lost_frames() || mic.env[s].lost_frames(), oerr.load(Ordering::Relaxed) || mic.err.load(Ordering::Relaxed) || lp.as_ref().map(|c| c.err.load(Ordering::Relaxed)).unwrap_or(false));
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let host = cpal::default_host();
    let out_dev = host.default_output_device().expect("output");
    let in_dev = host.default_input_device().expect("input");
    println!("{{\"out\":{:?},\"in\":{:?},\"out_cfg\":\"{:?}\",\"in_cfg\":\"{:?}\"}}", out_dev.description().ok().map(|d| d.name().to_string()), in_dev.description().ok().map(|d| d.name().to_string()), out_dev.default_output_config().unwrap(), in_dev.default_input_config().unwrap());
    match args.get(1).map(String::as_str) {
        Some("reopen") => {
            let n: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(30);
            let starts: Vec<f64> = GROUP.iter().map(|g| g + 2.0).collect();
            for i in 0..n {
                let r = session(&out_dev, &in_dev, &starts, 4.6, None, true);
                for l in r.lines() { println!("{{\"mode\":\"reopen\",\"open\":{},\"r\":{}}}", i, l); }
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        Some("persist") => {
            let groups = [2.0, 6.0, 12.0, 27.0, 72.0, 98.0, 108.0, 140.0, 200.0];
            let starts: Vec<f64> = groups.iter().flat_map(|g| GROUP.iter().map(move |o| g + o)).collect();
            // The pause lands in monitor time 100 s; the output cursor stops while paused, so
            // monitor seconds after it play 5 s later in wall time.
            let r = session(&out_dev, &in_dev, &starts, 203.0, Some((100.0, 5.0)), true);
            for l in r.lines() { println!("{{\"mode\":\"persist\",\"r\":{}}}", l); }
        }
        _ => eprintln!("usage: probe-1420 reopen N | persist"),
    }
}
