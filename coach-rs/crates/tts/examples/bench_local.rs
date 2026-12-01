//! `cargo run --release -p lc-tts --example bench_local [rate] [threads] [out_dir]`
//! Local Piper: time to first audio (first sentence) + CPU per line on real coach lines.
use std::time::Instant;

use lc_tts::{Audio, PiperSynth, Synth};

const LINES: [&str; 15] = [
    "Máu còn 19%: lùi lại hoặc biến về.",
    "Còn 47 giây ra Baron. Đẩy lính rồi cắm mắt.",
    "CS đang 2.0 mỗi phút. Tập trung last hit.",
    "Team đang đánh nhau, chạy tới ngay, đừng ăn lính.",
    "Rồng ra lúc 5:00, chuẩn bị đẩy đường dưới.",
    "Địch đang chết 2 người, ép trụ ngay.",
    "Bình tĩnh, một mạng chưa quyết định trận.",
    "Sứ Giả đang có trên bản đồ.",
    "Rừng địch vừa lộ ở đường trên.",
    "Mua mắt kiểm soát trước khi quay lại đường.",
    "Đã kết nối, trận đang ở phút 12.",
    "Đừng đổi chiêu tiếp khi máu thấp.",
    "Cắm mắt bụi sông trước 1 phút 20.",
    "Ưu tiên giảm hồi chiêu và sức mạnh phép.",
    "Trụ ngoài đường giữa sắp vỡ, xoay xuống rồng.",
];

fn cpu_ms() -> f64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut a, mut b, mut k, mut u) = (z, z, z, z);
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u) };
    let f = |t: FILETIME| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 10_000.0;
    f(k) + f(u)
}

fn pct(v: &[f64], p: f64) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let k = (v.len() - 1) as f64 * p;
    let (f, c) = (k.floor() as usize, k.ceil() as usize);
    v[f] + (v[c] - v[f]) * (k - f as f64)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let rate = a.get(1).cloned().unwrap_or("+25%".into());
    let threads: usize = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(1);
    let out = a.get(3).map(std::path::PathBuf::from);
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    let mut s = PiperSynth::new(lc_tts::models::models_dir(), &rate, threads, false);
    let (t, c) = (Instant::now(), cpu_ms());
    s.prepare().expect("prepare");
    println!("load+warm {:.0} ms, cpu {:.0} ms", t.elapsed().as_secs_f64() * 1000.0, cpu_ms() - c);
    let (mut first, mut cpu, mut aud) = (vec![], vec![], vec![]);
    for (i, line) in LINES.iter().enumerate() {
        let (t0, c0) = (Instant::now(), cpu_ms());
        let mut f = None;
        let mut ms = 0.0;
        let mut pcm: Vec<i16> = vec![];
        s.synth(line, &mut |a| {
            f.get_or_insert(t0.elapsed().as_secs_f64() * 1000.0);
            ms += a.duration_ms();
            if let Audio::Pcm { samples, .. } = &a {
                pcm.extend_from_slice(samples);
            }
            true
        })
        .expect("synth");
        first.push(f.unwrap_or(f64::NAN));
        cpu.push(cpu_ms() - c0);
        aud.push(ms);
        if let Some(d) = &out {
            let _ = std::fs::create_dir_all(d);
            let _ = std::fs::write(d.join(format!("{i:02}.wav")), lc_tts::wav_encode(22050, &pcm));
        }
    }
    let rss = {
        use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        let mut pmc: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        unsafe {
            GetProcessMemoryInfo(windows_sys::Win32::System::Threading::GetCurrentProcess(), &mut pmc, std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32)
        };
        pmc.WorkingSetSize as f64 / 1048576.0
    };
    println!(
        "rust piper vais1000 rate={rate} threads={threads}: first-audio p50 {:.0} ms p90 {:.0} ms max {:.0} ms; cpu/line {:.0} ms; cpu per audio s {:.0} ms; audio/line {:.2} s; RSS {:.0} MB",
        pct(&first, 0.5),
        pct(&first, 0.9),
        first.iter().cloned().fold(0.0, f64::max),
        cpu.iter().sum::<f64>() / cpu.len() as f64,
        cpu.iter().sum::<f64>() / (aud.iter().sum::<f64>() / 1000.0),
        aud.iter().sum::<f64>() / aud.len() as f64 / 1000.0,
        rss
    );
}
