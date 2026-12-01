//! Benchmark lõi nóng, kiểu `crates/dbx-core/tests/performance_benchmarks.rs` của dbx (github.com/t8y2/dbx):
//! test thường (không cần nightly/criterion), dữ liệu tổng hợp cỡ thật, ngưỡng thời gian RỘNG (chỉ bắt hồi quy
//! cỡ bậc độ lớn, không flaky trên máy đang bận), in số đo để so sánh trước/sau.
//!
//!   cargo test --release -p lol-coach --test performance_benchmarks -- --nocapture --test-threads=1
//!
//! Đặt ở `app/tests` (app phụ thuộc mọi crate) thay vì `crates/*/tests` để không chạm crate đang có người sửa
//! (coach/aram/draft). Chỉ dùng API công khai: TipSelector::select, AugmentDb::match_title, ItemNames::name.
//! Ngưỡng tính cho bản --release; bản debug chậm hơn ~10-30 lần nên ngưỡng được nhân `SLACK`.
use std::collections::HashMap;
use std::hint::black_box;
use std::time::{Duration, Instant};

use lc_aram::augments::{sample_db, Augment, AugmentDb, RawDb};
use lc_coach::selector::TipSelector;
use lc_ddragon::items::ItemNames;

const SLACK: u32 = if cfg!(debug_assertions) { 30 } else { 1 };

/// Chạy `f` `iters` lần (sau 1 lượt làm nóng), trả về thời gian trung bình mỗi lần; in kết quả.
fn bench<R>(name: &str, iters: u32, budget_per_iter: Duration, mut f: impl FnMut(u32) -> R) -> Duration {
    black_box(f(0));
    let t0 = Instant::now();
    for i in 0..iters {
        black_box(f(i));
    }
    let per = t0.elapsed() / iters;
    let limit = budget_per_iter * SLACK;
    println!("[bench] {name:<40} {per:>10.2?}/lần  (ngưỡng {limit:?}, {iters} lần)");
    assert!(per <= limit, "{name}: {per:?}/lần vượt ngưỡng {limit:?}");
    per
}

// ---------------------------------------------------------------- chọn tip (lc-coach TipSelector)

fn tip_pool() -> Vec<String> {
    let base = [
        "Rồng Lửa xuất hiện sau 45 giây, gom đội về hố rồng",
        "Jinx đang dùng Tốc Biến, ép giao tranh ngay",
        "Mua Giáp Gai: đội địch có 3 tướng hồi máu",
        "Đẩy đường dưới rồi về mua đồ, bạn đang có 1450 vàng",
        "Baron còn 30 giây, cắm mắt khu vực sông trên",
        "Đi rừng địch vừa xuất hiện ở đường trên",
        "Trụ ngoài đường giữa sắp vỡ, tránh giao tranh 4v5",
        "Bạn chết 3 lần liên tiếp: chơi an toàn, đứng sau đỡ đòn",
    ];
    (0..40).map(|i| format!("{} ({i})", base[i % base.len()])).collect()
}

#[test]
fn bench_tip_selector_select() {
    let pool = tip_pool();
    let kinds: HashMap<String, String> = HashMap::new();
    let mut sel = TipSelector::new();
    // một tick game mỗi giây, ~8 ứng viên mỗi tick (cỡ thật của SrCoach::step), 1 giờ trận
    bench("TipSelector::select (8 ứng viên/tick)", 3600, Duration::from_micros(200), |i| {
        let t = i as f64;
        let start = (i as usize * 3) % (pool.len() - 8);
        sel.select(&pool[start..start + 8], t, &kinds)
    });
}

#[test]
fn bench_tip_selector_offer_burst() {
    let pool = tip_pool();
    let mut sel = TipSelector::new();
    bench("TipSelector::offer (40 tip dồn)", 2000, Duration::from_micros(400), |i| {
        let t = i as f64 * 0.5;
        for tip in &pool {
            sel.offer(tip, t, None);
        }
        sel.pending_len()
    });
}

// ---------------------------------------------------------------- so khớp tên lõi (lc-aram AugmentDb)

fn big_augment_db(n: usize) -> AugmentDb {
    let mut augs: Vec<Augment> = sample_db().augments;
    let words_en = ["Blade", "Storm", "Guardian", "Frost", "Ember", "Vampire", "Arcane", "Titan", "Swift", "Echo", "Thorn", "Lunar"];
    let words_vi = ["Lưỡi", "Bão", "Hộ Vệ", "Băng", "Than Hồng", "Ma Cà Rồng", "Bí Thuật", "Khổng Lồ", "Thần Tốc", "Vọng", "Gai", "Nguyệt"];
    let mut i = 0usize;
    while augs.len() < n {
        let (a, b) = (i % words_en.len(), (i / words_en.len()) % words_en.len());
        let en = format!("{} {} {}", words_en[a], words_en[b], i);
        let vi = format!("{} {} {}", words_vi[a], words_vi[b], i);
        augs.push(Augment {
            id: format!("syn{i}"),
            key: format!("syn{i}"),
            name_en: en,
            name_vi: vi,
            desc_en: "Gain 20% attack speed and heal on hit.".into(),
            rarity: (i % 3) as i64,
            modes: vec!["KIWI".into()],
            ..Default::default()
        });
        i += 1;
    }
    AugmentDb::new(RawDb { source: "bench".into(), patch: "bench".into(), augments: augs }, None, None)
}

#[test]
fn bench_augment_match_title() {
    let t0 = Instant::now();
    let db = big_augment_db(300);
    println!("[bench] AugmentDb::new (300 lõi)                    {:>10.2?}", t0.elapsed());
    // chuỗi OCR có nhiễu: dấu sai, thiếu chữ, chữ thừa
    let queries = ["Bao Gai 7", "Ma Ca Rong Lưỡi 125", "Thần Tốc Vọng 33", "Khong Lo Bang 2O1", "xxxx yyyy", "Frost Echo 99", "Băng Nguyệt 280"];
    bench("AugmentDb::match_title (300 lõi, OCR nhiễu)", 3000, Duration::from_millis(5), |i| {
        let (a, s, _) = db.match_title(queries[i as usize % queries.len()]);
        (a.map(|a| a.id.len()), s)
    });
}

// ---------------------------------------------------------------- tra tên đồ (lc-ddragon ItemNames)

#[test]
fn bench_item_name_lookup() {
    let names: HashMap<i64, String> = (0..700).map(|k| (1000 + k * 7, format!("Món đồ số {k}"))).collect();
    let items = ItemNames { version: Some("bench".into()), names };
    // trúng bảng (đường nóng của mỗi tip có tên đồ)
    bench("ItemNames::name (trúng bảng)", 200_000, Duration::from_micros(2), |i| items.name(1000 + (i as i64 % 700) * 7).len());
    // trượt -> bảng dự phòng / "món #id" (chỉ log lần đầu mỗi id)
    bench("ItemNames::name (trượt, dự phòng)", 20_000, Duration::from_micros(20), |i| items.name(900_000 + (i as i64 % 5)).len());
}
