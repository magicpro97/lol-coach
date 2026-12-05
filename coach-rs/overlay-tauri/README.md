# overlay-tauri: overlay lol-coach (Tauri v2 + React + TypeScript + TailwindCSS)

Một exe duy nhất, **không cần Python**: engine Rust (crate `lol-coach` ở `coach-rs/app`, lib `lol_coach`) chạy
**cùng tiến trình** với overlay. Không spawn `python`, không tiến trình con nào ngoài WebView2.

* `Engine::start(EngineOptions::production_with(cfg, speaker))`: luồng "engine" poll Live Client API, coach SR /
  ARAM Mayhem (OCR Windows chỉ khi bấm nút hoặc ở mốc cấp lõi 3/7/11/15), luồng chọn tướng.
* Nút giao diện → `lol_coach::Command` qua `CommandSender`; `EngineEvent` → sự kiện Tauri `tip` / `cards` / `status`
  (ánh xạ thuần trong `src-tauri/src/bridge.rs`, có test, payload khớp kiểu TS trong `src/api.ts`).
* TTS: chỉ tiếng Việt, lc-tts (Piper vi-VN chạy trên máy). Engine tự đọc tip `say=true`; overlay **không** đọc lại,
  chỉ hiện lỗi TTS / kết quả "Thử giọng" thành tip hệ thống.
* Một bản duy nhất: mutex `lol-coach-rs-engine` (chung với `lol-coach.exe`) + `lol-coach-overlay-tauri` (chung với
  overlay Tauri bản cũ). Tiến trình BELOW_NORMAL. Log ISO 8601 (lc-log).

## Cấu trúc

```
overlay-tauri/
  header.html, log.html, cards.html   3 trang = 3 cửa sổ
  src/
    api.ts            cầu nối invoke/listen (không polling)
    header.tsx        MỘT hình tròn trạng thái (kéo = dời, bấm = menu cùng hàng: OCR, Đổi lõi, Tạm dừng/Tiếp tục,
                      Chọn lõi 1..n khi có thẻ, Thử giọng, Lịch sử, Nền −/+, Đặt lại, Thoát); menu tự thu lại
    log.tsx           tip: mặc định chỉ tip đang đọc; nút "Lịch sử" bật = các tip gần đây (tối đa max_tips)
    cards.tsx         dải thẻ lõi ARAM Mayhem (canh theo --u = 1% chiều cao màn hình); nhận chuột khi hiện
    AugmentCard.tsx   thẻ kiểu Apple: bậc S+/S/A/B, tỉ lệ thắng + thanh, tỉ lệ chọn, tag, "Khuyên Dùng",
                      "✓ Đã chọn", keycap 1/2/3; BẤM thẻ = chọn lõi (`pick_card`)
    index.css         kiểu Apple: nền tối trung tính rgba, một màu nhấn #0066cc/#2997ff, thang 4/8 px, KHÔNG backdrop-filter
  src-tauri/
    src/main.rs       engine in-process + luồng engine-pump, 3 cửa sổ, lệnh, kiểm affinity mỗi 2 s
    src/bridge.rs     lệnh giao diện -> Command, EngineEvent -> payload (thuần, có test không cần GUI)
    src/win.rs        Win32: affinity, TOOLWINDOW|NOACTIVATE, ShowWindow không kích hoạt (KHÔNG hook chuột)
    src/recover.rs    tự phục hồi WebView2
    src/config.rs     overlay_config.json: LOL_COACH_CONFIG, LOL_COACH_DIR, file có sẵn cạnh exe/thư mục cha, hoặc ~/lol_coach_logs
  tools/build.ps1, tools/measure_fps.ps1, tools/measure_fps.md
```

## Build / chạy (một lượt, khi ĐÃ TẮT game)

```powershell
cd F:\2026\lol-coach\coach-rs\overlay-tauri
powershell -ExecutionPolicy Bypass -File tools\build.ps1           # npm install (lần đầu) + tauri build --no-bundle
& .\src-tauri\target\release\lol-coach-overlay-tauri.exe           # chạy thật: engine Rust in-process, KHÔNG cần Python
$env:LOL_COACH_DEMO=1; & .\src-tauri\target\release\lol-coach-overlay-tauri.exe   # xem giao diện với tip + thẻ lõi mẫu
powershell -ExecutionPolicy Bypass -File tools\build.ps1 -Test     # chỉ chạy test cầu nối (không GUI)
powershell -ExecutionPolicy Bypass -File tools\measure_fps.ps1     # đo CPU/GPU/RAM trước-sau (≤15 s mỗi pha)
```

Toolchain dùng GNU (llvm-mingw), giống workspace coach-rs; `src-tauri/.cargo/config.toml` trỏ shim libgcc dùng chung của
máy build (chỉ là thư viện link). Nhớ unset `CARGO_TARGET_DIR`. Lần build đầu sau khi chuyển sang engine in-process lâu hơn
(biên dịch thêm các crate lc-*: api, aram + OCR Windows, draft, tts...). Không cần cài Python hay pip gì cả.

Biến môi trường:

| Biến | Tác dụng |
|---|---|
| `LOL_COACH_CONFIG` | đường dẫn file `overlay_config.json` |
| `LOL_COACH_DIR` | thư mục chứa `overlay_config.json` |
| `LOL_COACH_TTS_*`, `LOL_COACH_VOICE`, `LOL_COACH_RATE` | tuỳ chọn lc-tts (giọng bắt buộc vi-VN) |
| `LOL_COACH_DEMO=1` | phát dữ liệu mẫu (`burst`: thêm 300 tip) |
| `LOL_COACH_ALLOW_CAPTURE=1` | tắt chống capture, chỉ để debug |
| `LOL_COACH_WEBVIEW_ARGS` | thêm cờ cho WebView2 |

Log ghi theo giờ ISO 8601 vào `%USERPROFILE%\lol_coach_logs\overlay_tauri.log` (overlay, engine và TTS cùng một file).

## Hình tròn trạng thái

| Màu | Nghĩa |
|---|---|
| xám `#8e8e93` | chờ trận |
| xanh lá `#32c25a` | trong trận, đang coach |
| vàng `#f2c230` | tạm dừng |
| đỏ `#f2564b` | engine dừng / lỗi |
| lam `#2997ff` | đang OCR hoặc đang đọc TTS (ước lượng theo độ dài câu, vì lc-tts không báo lúc đọc xong) |

Bấm hình tròn mở menu cùng hàng (cửa sổ chỉ rộng thêm, không cao thêm nên log không nhảy). Menu tự thu khi rời chuột
~0.9 s, sau một lệnh (OCR, Tạm dừng, Chọn lõi, Thử giọng, Đặt lại) hoặc 8 s không đụng tới. "Lịch sử" và "Nền −/+" giữ
menu mở. "Lịch sử" lưu vào `overlay_config.json` (`"show_history": true/false`, mặc định false = chỉ tip đang đọc;
đọc xong tip còn hiện `hide_after_s` giây rồi mờ dần 200 ms).

## Thiết kế chuột (không hook WH_MOUSE_LL)

* **log** luôn xuyên chuột (`set_ignore_cursor_events(true)` → `WS_EX_TRANSPARENT|WS_EX_LAYERED`): mọi nút chuột và con lăn đều đi thẳng vào game.
* **cards** xuyên chuột khi ẩn; khi dải thẻ lõi hiện (`out.cards` khác None) thì nhận chuột để bấm thẻ, và trả lại xuyên chuột ngay khi ẩn. Script kiểm lại mỗi 2 s.
* **header** là một cửa sổ nhỏ, vừa khít nội dung (menu đóng: đúng hình tròn 28×28 px logic), có nhận chuột. Chỉ vùng header nhìn thấy mới chặn chuột.
  **Hạn chế:** chuột phải, chuột giữa và con lăn *trên đúng vùng header* không xuyên xuống game.
  `WM_NCHITTEST` không phân biệt được nút chuột, còn `HTTRANSPARENT` chỉ chuyển tiếp trong cùng một thread, không sang cửa sổ game.
  Cách khắc phục:
  * kéo header ra góc màn hình;
  * hoặc đặt `"header_requires_ctrl": true`. Khi đó header cũng xuyên chuột hoàn toàn, và chỉ nhận chuột khi **giữ Ctrl** lúc con trỏ ở trên header.
    Chế độ này thăm dò `GetAsyncKeyState`/`GetCursorPos` 20 lần mỗi giây trên một luồng ngủ: không hook, không vẽ.
* `WS_EX_NOACTIVATE` cộng subclass `WM_MOUSEACTIVATE → MA_NOACTIVATE`: bấm vào header không cướp focus của game.

## Hiệu năng

* Không có vòng requestAnimationFrame, không animation lặp, không backdrop-filter/blur, không Framer Motion.
  Hiệu ứng xuất hiện chỉ là một keyframe CSS 180 ms chạy đúng một lần.
* DOM chỉ đổi khi Rust phát sự kiện `tip`, `status` hoặc `cards`. Kích thước được đo đồng bộ bằng `getBoundingClientRect` trong `useLayoutEffect` (không dùng ResizeObserver).
* Cửa sổ log ẩn hẳn (`SW_HIDE`) khi chưa có tip, hoặc sau `hide_after_s` (mặc định 30 s) không có tip mới. Cửa sổ thẻ lõi chỉ hiện trong màn chọn lõi.
* Tiến trình chạy ở mức BELOW_NORMAL (`lol_coach::sys::lower_process_priority`), đặt trước khi WebView2 khởi động nên các tiến trình con kế thừa; engine và TTS là luồng trong cùng tiến trình nên cũng BELOW_NORMAL.
* `--disable-gpu` cho WebView2 **mặc định TẮT** vì chưa kiểm được nó có làm hỏng nền trong suốt không. Bật bằng `"webview_disable_gpu": true`, rồi đo lại bằng `measure_fps.ps1`.

### Học từ dbx (github.com/t8y2/dbx, 2026-12-01)

* **Release profile**: `panic = "abort"`, `lto = true`, `codegen-units = 1`, `opt-level = "s"`, `strip`. Cùng mã nguồn: exe 12,32 MB → 5,57 MB.
  Panic hook ghi `[PANIC]` + backtrace (giờ ISO) vào `overlay_tauri.log` trước khi abort. Job object `KILL_ON_JOB_CLOSE`
  bảo đảm msedgewebview2 không mồ côi khi abort hoặc bị kill (đã kiểm: kill exe gốc → 0 tiến trình con sót).
* **Tự phục hồi WebView2** (`src-tauri/src/recover.rs`): handler `ProcessFailed` qua API công khai `with_webview` (không vendor wry).
  Renderer chết/treo → `Reload()` đúng cửa sổ đó (cooldown 5 s, tối đa 5 lần/30 phút mỗi cửa sổ). Browser chết → đóng và tạo lại
  cả 3 cửa sổ (cooldown 30 s, tối đa 3 lần/giờ). GPU/utility → chỉ ghi log. Hết ngân sách → tip hệ thống. Log `[RECOVER] ...`.
* **DOM density**: log chỉ giữ `max_tips` tip (cả state JS lẫn DOM); tip gửi riêng tới cửa sổ log (`emit_to`), thẻ lõi riêng tới
  cửa sổ thẻ; mã thẻ lõi (`AugmentCard`) là chunk tải động khi lần đầu có bộ thẻ. Đo: idle 52 nút / 5,0 MB heap (3 trang),
  300 tip dồn → 140 nút / 7,0 MB (không phình theo số tip).
* **Không nhân bản dữ liệu**: tip là `Arc<TipOut>`, bộ thẻ là `Arc<[AugmentCard]>`; hàng đợi tip Rust giới hạn `2 × max_tips` (≤ 24).
* **Đo**: `..\tools\perf_measure.ps1` (mỗi mẫu một tiến trình mới, 3 mẫu, trung vị, RSS cả cây gồm msedgewebview2, CPU).
  `LOL_COACH_PERF=1` cho mutex riêng + log `[PERF] page=.. nodes=.. heap_mb=..`; `LOL_COACH_DEMO=burst` phát 300 tip.

## Engine ↔ overlay (in-process, kênh `std::sync::mpsc`)

| Giao diện | `lol_coach::Command` |
|---|---|
| 📷 OCR / ↻ Đổi lõi (chờ 350 ms) | `Ocr` |
| ⏸ Tạm dừng / ▶ Tiếp tục | `Pause` / `Resume` (engine xả hàng đợi TTS khi dừng) |
| Bấm thẻ lõi 1..3 (cửa sổ thẻ) | `pick_card(index)` → `Pick { index }`; nếu game đang giữ focus thì `SendInput` đúng một lần nhấn/nhả phím 1..3 để màn chọn lõi của game chọn cùng thẻ. Không có đề xuất đang chờ = không gửi gì |
| Chọn lõi 1..n (menu hình tròn, dự phòng) | `Pick { index }`; thẻ đó có huy hiệu "✓ Đã chọn" ~1,2 s rồi ẩn |
| Đặt lại | `Reset` |
| 🔊 Thử giọng | `TtsTest` |
| ◐−/◐+ (độ đục) | không qua engine: lưu `overlay_config.json` |

| `EngineEvent` | Sự kiện Tauri (kiểu TS trong `src/api.ts`) |
|---|---|
| `Tip(TipOut)` | `tip` → cửa sổ log (`Tip`: id, when, ts, text, parts, category, high, error). `say=true` đã được engine đọc |
| `Augments { level, cards }` | `cards` → cửa sổ thẻ (`CardsPayload`: cards, level, picked) + `status.cards_shown/cards_n` |
| `AugmentsHide` | `cards` rỗng (chờ hết huy hiệu "Đã chọn" nếu vừa bấm Chọn lõi) |
| `Status { paused, in_game }` | `status`; ra khỏi trận thì ẩn thẻ |
| `Error { text }` | `tip` đỏ `[LỖI] ...` |
| `Exit` | `status.engine_dead` → nút ⟳ Chạy lại engine |

Thẻ: tối đa 3, thứ tự trái → phải trên màn hình; bậc S+/S/A/B; tỉ lệ 0..1 (`null` = không có dữ liệu).

Chọn lõi: bấm thẻ trong overlay (hoặc phím 1/2/3 trong game khi thẻ đang hiện). Overlay chỉ gửi đúng một lần
nhấn/nhả phím số tương ứng qua `SendInput`, không modifier, không phím khác, và chỉ khi cửa sổ tiền cảnh là
`League of Legends.exe`/lớp `RiotWindowClass` — không gõ gì vào cửa sổ khác. Khi thẻ hiện, một luồng poll
`GetAsyncKeyState` 50 ms (không hook) bắt phím 1/2/3 hàng số và numpad để ghi nhận pick người chơi đã bấm trong
game, và bỏ qua ~200 ms sau `SendInput` của chính overlay để không ghi nhận hai lần.

Vị trí/kích thước thẻ lấy từ `overlay_config.json`, cần chỉnh theo màn hình thật:
`aug_top` (đỉnh dải thẻ, tính theo phần chiều cao màn hình), `aug_card_w` và `aug_gap` (tính theo phần bề rộng vùng 16:9).
Mặc định gọn: `aug_card_w` 0.14, `aug_gap` 0.03 — ở 1080p mỗi thẻ ~269 px, cả dải 3 thẻ ~930 px (không phủ kín màn hình).
Cửa sổ thẻ đo cả padding trên/dưới của thẻ (huy hiệu bậc nổi + mép tag) nên không cắt chữ; đo lại khi font tải xong.
