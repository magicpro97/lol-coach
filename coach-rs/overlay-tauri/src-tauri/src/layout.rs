//! Xếp vị trí 3 cửa sổ overlay (px vật lý) sao cho KHÔNG giao nhau và nằm trong màn hình.
//! Hàm thuần, không gọi Win32/Tauri -> có unit test (`cargo test`).
//!
//! * header: do người chơi kéo, giữ nguyên (chỉ là vật cản).
//! * cards (thẻ lõi): canh giữa ngang màn hình, đỉnh ở `cards_top`; nếu đè header thì dời xuống dưới header,
//!   không được thì lên trên header; vẫn không được thì giữ chỗ gốc và báo `cards_overlap`.
//! * log: ưu tiên ngay dưới header, rồi trên header, rồi dưới thẻ lõi; không đủ chỗ thì cắt bớt chiều cao
//!   (tip mới ở trên cùng nên phần bị cắt là tip cũ); chỗ còn < `min_log_h` thì ẩn log khi thẻ lõi đang hiện.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct R {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl R {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> R {
        R { x, y, w, h }
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    /// giao nhau (chạm mép không tính)
    pub fn intersects(&self, o: &R) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
    fn h_overlap(&self, x: i32, w: i32) -> bool {
        self.x < x + w && x < self.right()
    }
    pub fn inside(&self, m: &R) -> bool {
        self.x >= m.x && self.y >= m.y && self.right() <= m.right() && self.bottom() <= m.bottom()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Input {
    /// màn hình chứa header
    pub mon: R,
    pub header: R,
    /// kích thước log muốn hiện (None = log ẩn)
    pub log: Option<(i32, i32)>,
    /// kích thước dải thẻ lõi muốn hiện (None = ẩn)
    pub cards: Option<(i32, i32)>,
    /// y tuyệt đối mong muốn cho đỉnh thẻ lõi (= mon.y + aug_top × mon.h)
    pub cards_top: i32,
    pub gap: i32,
    /// log thấp hơn mức này thì không hiện (px vật lý)
    pub min_log_h: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Out {
    pub log: Option<R>,
    pub cards: Option<R>,
    /// không tìm được chỗ cho thẻ lõi mà không đè header (header nằm giữa vùng thẻ)
    pub cards_overlap: bool,
    /// log bị cắt bớt chiều cao
    pub log_clipped: bool,
}

fn clamp_x(x: i32, w: i32, m: &R) -> i32 {
    if w >= m.w {
        m.x
    } else {
        x.clamp(m.x, m.right() - w)
    }
}

/// Chỗ trống đi xuống từ `y` (cột x..x+w) trước khi chạm vật cản / đáy màn hình. None nếu `y` nằm trong vật cản.
fn space_down(y: i32, x: i32, w: i32, obstacles: &[R], m: &R, gap: i32) -> Option<i32> {
    if y < m.y {
        return None;
    }
    let mut limit = m.bottom();
    for o in obstacles {
        if !o.h_overlap(x, w) {
            continue;
        }
        if o.y <= y && y < o.bottom() + gap {
            return None;
        }
        if o.y >= y {
            limit = limit.min(o.y - gap);
        }
    }
    Some((limit - y).max(0))
}

/// Chỗ trống đi lên từ `bottom` (đáy cửa sổ) trước khi chạm vật cản / đỉnh màn hình.
fn space_up(bottom: i32, x: i32, w: i32, obstacles: &[R], m: &R, gap: i32) -> Option<i32> {
    if bottom > m.bottom() {
        return None;
    }
    let mut limit = m.y;
    for o in obstacles {
        if !o.h_overlap(x, w) {
            continue;
        }
        if o.y - gap < bottom && bottom <= o.bottom() {
            return None;
        }
        if o.bottom() <= bottom {
            limit = limit.max(o.bottom() + gap);
        }
    }
    Some((bottom - limit).max(0))
}

fn place_cards(i: &Input, w: i32, h: i32) -> (R, bool) {
    let m = &i.mon;
    let (w, h) = (w.min(m.w), h.min(m.h));
    let x = m.x + (m.w - w) / 2;
    let clamp_y = |y: i32| y.clamp(m.y, m.bottom() - h);
    let want = R::new(x, clamp_y(i.cards_top), w, h);
    let hdr = i.header.intersects(&R::new(m.x, m.y, m.w, m.h)).then_some(i.header);
    let free = |r: &R| hdr.map_or(true, |hd| !r.intersects(&R::new(hd.x - i.gap, hd.y - i.gap, hd.w + 2 * i.gap, hd.h + 2 * i.gap)));
    if free(&want) {
        return (want, false);
    }
    let hd = i.header;
    for y in [hd.bottom() + i.gap, hd.y - i.gap - h] {
        let r = R::new(x, y, w, h);
        if r.inside(m) && free(&r) {
            return (r, false);
        }
    }
    (want, true)
}

pub fn solve(i: &Input) -> Out {
    let m = i.mon;
    let mut out = Out { log: None, cards: None, cards_overlap: false, log_clipped: false };
    if let Some((w, h)) = i.cards {
        let (r, ov) = place_cards(i, w, h);
        out.cards = Some(r);
        out.cards_overlap = ov;
    }
    let Some((lw, lh)) = i.log else { return out };
    let lw = lw.min(m.w);
    let lh = lh.min(m.h);
    let mut obstacles = vec![i.header];
    if let Some(c) = out.cards {
        obstacles.push(c);
    }
    let x = clamp_x(i.header.x, lw, &m);
    // (y đỉnh, chỗ trống)
    let mut cands: Vec<(i32, i32)> = vec![];
    // 1. ngay dưới header
    if let Some(s) = space_down(i.header.bottom() + i.gap, x, lw, &obstacles, &m, i.gap) {
        cands.push((i.header.bottom() + i.gap, s));
    }
    // 2. ngay trên header (log mọc lên)
    if let Some(s) = space_up(i.header.y - i.gap, x, lw, &obstacles, &m, i.gap) {
        let h = s.min(lh);
        cands.push((i.header.y - i.gap - h, s));
    }
    // 3. dưới thẻ lõi
    if let Some(c) = out.cards {
        if let Some(s) = space_down(c.bottom() + i.gap, x, lw, &obstacles, &m, i.gap) {
            cands.push((c.bottom() + i.gap, s));
        }
    }
    let full = cands.iter().find(|(_, s)| *s >= lh).copied();
    let pick = full.or_else(|| cands.iter().copied().max_by_key(|(_, s)| *s));
    if let Some((y, s)) = pick {
        let h = s.min(lh);
        if h >= i.min_log_h.min(lh) && h > 0 {
            out.log_clipped = h < lh;
            out.log = Some(R::new(x, y, lw, h));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: R = R::new(0, 0, 1920, 1080);

    fn input(header: R, log: Option<(i32, i32)>, cards: Option<(i32, i32)>) -> Input {
        Input { mon: MON, header, log, cards, cards_top: (1080.0 * 0.17) as i32, gap: 6, min_log_h: 60 }
    }

    fn assert_clean(i: &Input, o: &Out) {
        let mut rs = vec![("header", i.header)];
        if let Some(l) = o.log {
            assert!(l.inside(&i.mon), "log ra ngoài màn hình: {l:?}");
            rs.push(("log", l));
        }
        if let Some(c) = o.cards {
            assert!(c.inside(&i.mon), "thẻ ra ngoài màn hình: {c:?}");
            if !o.cards_overlap {
                rs.push(("cards", c));
            }
        }
        for a in 0..rs.len() {
            for b in a + 1..rs.len() {
                assert!(!rs[a].1.intersects(&rs[b].1), "{} giao {}: {:?} {:?} (input {i:?})", rs[a].0, rs[b].0, rs[a].1, rs[b].1);
            }
        }
        // log không bao giờ đè thẻ lõi, kể cả khi thẻ buộc phải đè header
        if let (Some(l), Some(c)) = (o.log, o.cards) {
            assert!(!l.intersects(&c), "log giao thẻ: {l:?} {c:?}");
        }
    }

    #[test]
    fn log_below_header() {
        let i = input(R::new(20, 20, 560, 44), Some((540, 300)), None);
        let o = solve(&i);
        assert_eq!(o.log, Some(R::new(20, 70, 540, 300)));
        assert_clean(&i, &o);
    }

    /// kịch bản lỗi thật: header (20,20), log 6 tip cao ~420 px, thẻ lõi 1344×150 ở y=183 -> trước đây đè nhau
    #[test]
    fn log_and_cards_do_not_overlap() {
        let i = input(R::new(20, 20, 560, 44), Some((540, 420)), Some((1344, 150)));
        let o = solve(&i);
        let (l, c) = (o.log.unwrap(), o.cards.unwrap());
        assert!(!l.intersects(&c));
        assert_clean(&i, &o);
    }

    #[test]
    fn header_at_bottom_log_goes_up() {
        let i = input(R::new(20, 1000, 560, 44), Some((540, 300)), None);
        let o = solve(&i);
        let l = o.log.unwrap();
        assert!(l.bottom() <= 1000 - 6, "{l:?}");
        assert_clean(&i, &o);
    }

    #[test]
    fn cards_move_off_header() {
        // header kéo vào giữa trên, đúng chỗ thẻ lõi
        let i = input(R::new(800, 170, 500, 44), Some((540, 200)), Some((1344, 150)));
        let o = solve(&i);
        assert!(!o.cards_overlap);
        assert_clean(&i, &o);
    }

    #[test]
    fn hidden_windows_stay_hidden() {
        let i = input(R::new(20, 20, 560, 44), None, None);
        assert_eq!(solve(&i), Out { log: None, cards: None, cards_overlap: false, log_clipped: false });
    }

    #[test]
    fn hidpi_ultrawide() {
        // 3440×1440 @150 %: kích thước đã nhân scale
        let mon = R::new(0, 0, 3440, 1440);
        let i = Input { mon, header: R::new(30, 30, 840, 66), log: Some((810, 630)), cards: Some((2016, 225)), cards_top: 245, gap: 9, min_log_h: 90 };
        let o = solve(&i);
        assert_clean(&i, &o);
        assert!(o.cards.unwrap().x == (3440 - 2016) / 2);
    }

    /// thuộc tính: với mọi vị trí header / kích thước, log không giao header/thẻ và nằm trong màn hình
    #[test]
    fn property_no_intersection() {
        let mut seed: u64 = 0x9e3779b97f4a7c15;
        let mut rnd = |n: i32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as i32
        };
        for _ in 0..20_000 {
            let hw = 200 + rnd(700);
            let hh = 30 + rnd(40);
            let header = R::new(rnd(1920 - hw), rnd(1080 - hh), hw, hh);
            let log = if rnd(4) == 0 { None } else { Some((240 + rnd(900), 20 + rnd(1200))) };
            let cards = if rnd(2) == 0 { None } else { Some((600 + rnd(1400), 80 + rnd(300))) };
            let i = Input { mon: MON, header, log, cards, cards_top: rnd(600), gap: 6, min_log_h: 60 };
            let o = solve(&i);
            assert_clean(&i, &o);
        }
    }
}
