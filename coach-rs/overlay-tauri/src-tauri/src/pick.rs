//! Luật thuần cho việc bấm thẻ lõi (không Tauri/Win32 -> unit test không cần GUI):
//! kiểm chỉ số thẻ, ánh xạ thẻ 1..3 -> phím số, và cửa sổ chặn phím sau SendInput của overlay.
//!
//! Phím gửi cho game đúng một lần nhấn/nhả VK_1..VK_3 (hàng số trên); poll trong game đọc cả numpad.

/// Sau SendInput của overlay, bỏ qua phím 1/2/3 trong bấy nhiêu ms để không ghi nhận hai lần.
pub const SUPPRESS_MS: u64 = 200;

/// VK_1..VK_3 (hàng số phía trên bàn phím).
pub const VK_MAIN: [u16; 3] = [0x31, 0x32, 0x33];
/// VK_NUMPAD1..VK_NUMPAD3.
pub const VK_NUMPAD: [u16; 3] = [0x61, 0x62, 0x63];

/// Thẻ `index` (1-based) có nằm trong dải đang hiện (tối đa 3 thẻ)?
pub fn valid_index(index: u32, cards: usize) -> bool {
    (1..=3).contains(&index) && index as usize <= cards
}

/// Phím gửi cho game khi bấm thẻ `index`; None nếu ngoài 1..3.
pub fn vk(index: u32) -> Option<u16> {
    (1..=3).contains(&index).then(|| VK_MAIN[index as usize - 1])
}

/// Còn trong cửa sổ chặn sau SendInput? `sent_at` = 0 nghĩa là chưa gửi lần nào.
pub fn suppressed(now: u64, sent_at: u64, window: u64) -> bool {
    sent_at != 0 && now.saturating_sub(sent_at) < window
}

/// Cạnh lên của phím: `prev` = trạng thái lần poll trước, `down` = lần này. Trả thẻ 1..3 vừa được nhấn.
pub fn edge(prev: [bool; 3], down: [bool; 3]) -> Option<u32> {
    (0..3).find(|&i| down[i] && !prev[i]).map(|i| i as u32 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_must_be_one_to_three_and_inside_the_offer() {
        assert!(valid_index(1, 3));
        assert!(valid_index(3, 3));
        assert!(!valid_index(0, 3));
        assert!(!valid_index(4, 3));
        assert!(!valid_index(1, 0), "không có thẻ thì mọi chỉ số đều sai");
        assert!(!valid_index(2, 1), "dải chỉ có 1 thẻ: không có thẻ 2");
    }

    #[test]
    fn card_index_maps_to_number_row_keys() {
        assert_eq!(vk(1), Some(0x31)); // VK_1
        assert_eq!(vk(2), Some(0x32));
        assert_eq!(vk(3), Some(0x33));
        assert_eq!(vk(0), None);
        assert_eq!(vk(4), None);
        assert_eq!(VK_NUMPAD, [0x61, 0x62, 0x63]);
    }

    #[test]
    fn suppression_covers_only_the_window_after_send() {
        assert!(!suppressed(10_000, 0, SUPPRESS_MS), "chưa gửi lần nào");
        assert!(suppressed(10_000, 9_801, SUPPRESS_MS), "199 ms sau SendInput");
        assert!(suppressed(10_199, 10_000, SUPPRESS_MS));
        assert!(!suppressed(10_200, 10_000, SUPPRESS_MS), "hết đúng 200 ms");
        assert!(!suppressed(10_500, 10_000, SUPPRESS_MS));
        assert!(suppressed(9_999, 10_000, SUPPRESS_MS), "đồng hồ lùi: vẫn coi là trong cửa sổ");
    }

    #[test]
    fn edge_fires_once_per_press() {
        assert_eq!(edge([false, false, false], [true, false, false]), Some(1));
        assert_eq!(edge([true, false, false], [true, false, false]), None, "giữ phím không lặp");
        assert_eq!(edge([true, false, false], [false, false, true]), Some(3));
        assert_eq!(edge([false, false, false], [false, false, false]), None);
    }
}
