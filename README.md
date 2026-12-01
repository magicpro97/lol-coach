# lol-coach

Coach Liên Minh Huyền Thoại realtime: đọc Riot Live Client Data API (`127.0.0.1:2999`) và gọi tên tiếng Việt bằng `edge-tts`, tip theo tướng, macro theo giai đoạn, cảnh báo chết dồn cụm / vàng chưa tiêu / tầm nhìn, gợi ý pick tướng qua LCU API. Tổng kết sau trận lưu trong `~/lol_coach_logs/`.

## Chạy

```bash
python lol_coach.py          # chờ trận, coach realtime
python lol_coach.py --test   # self-test (mock payload, không cần game)
```

Chỉ dùng thư viện chuẩn + `edge-tts` CLI + `ffplay`. Không đọc bộ nhớ game (Vanguard) — chỉ Live Client API và LCU local.

## Role Rừng (JUNGLE)

Khi bạn đi rừng, coach thêm:

- Lộ trình mở màn theo tướng và phe (xanh/đỏ), nhắc Trừng Phạt, cua, mốc gank cấp 3.
- Đếm ngược Rồng, Baron, Sứ Giả, Bọ Hư Không (60 s / 30 s trước, tính từ lần hạ mục tiêu thật của trận), điểm Soul/Elder.
- Gợi ý gank theo tình huống (đường đang thắng, lặn trụ, phản gank, rừng địch chết, gank ngược, mốc cấp 6/món đồ đầu) và nhắc dọn bãi khi gank hỏng.
- Nhịp farm: mốc 3:45, CS theo phút, về nhà khi đủ vàng hoặc máu thấp.
- Vị trí rừng địch lần cuối: **suy luận từ sự kiện và CS**, không phải vị trí thật (Live Client API không có tọa độ). Nhấn `j` trong console tương tác để nghe ngay; câu mới nhất cũng ghi ở `~/lol_coach_logs/enemy_jungler.txt`.
- Dự đoán lộ trình rừng theo meta của từng tướng (41 tướng) và theo phe ORDER/CHAOS, có mức tin cậy giảm khi bằng chứng mâu thuẫn. Các hằng số phụ thuộc bản cập nhật (hiện 16.21) nằm đầu tệp.
- Tổng kết sau trận có dòng `Rừng:` (mục tiêu hai bên, tham gia hạ gục, CS/phút).

Coach chỉ chạy ở Summoner's Rift (CLASSIC); ARAM và chế độ lạ bị tắt. Khi gắn vào giữa trận, coach bỏ qua toàn bộ sự kiện cũ và chỉ nói điều mới.

Ngoài rừng: nhận cả sự kiện `ChampionKill` (tên thật của API; trước đây chỉ nhận `Kill` nên các gợi ý dựa trên hạ gục không chạy được), khớp tên có/không `#tag` và tên hiển thị như "Lee Sin", "Kha'Zix".

## Chọn câu nói (`tip_selector.py`)

`Coach.detect()` sinh mọi câu ứng viên của một lượt poll; `Coach.step()` chỉ nói **một câu mỗi lượt**: điểm = độ ưu tiên của loại câu × hệ số pha trận (đi đường sớm < 8:00, đi đường giữa < 14:00, giữa trận < 25:00, cuối trận). Chống lặp: nhớ 20 câu gần nhất, không lặp cùng câu (và cùng loại nhắc nhở như vàng, CS, tầm nhìn) trong 5 phút; câu hết hạn (đếm ngược mục tiêu ~6 s) bị bỏ chứ không đọc muộn. Hằng số chỉnh ở đầu `tip_selector.py`. Câu ngắn, hành động đứng đầu. Thêm: giao tranh 3+ mạng trong 10 s, chết một mạng (nhắc bình tĩnh), mốc cấp 2/3/6/9/11/16, máu thấp, đối thủ đường xong đồ (tên vi_VN), KDA 0/3 và 3/0, nhắc bấm Tab. Thiếu vị trí từ API: tự suy (Trừng Phạt = rừng, đồ hỗ trợ = hỗ trợ), không được thì hỏi một lần; trong console bấm `1`–`5` (Trên, Rừng, Giữa, Dưới, Hỗ Trợ) để trả lời. Coach chạy ở độ ưu tiên BELOW_NORMAL để không ảnh hưởng FPS.

## Overlay Rust (`overlay-rs/`)

```bash
cd overlay-rs && cargo build --release        # exe: overlay-rs/target/release/lol-coach-overlay.exe
overlay-rs/target/release/lol-coach-overlay.exe
```

Cửa sổ luôn nổi, nền trong suốt, kéo bằng thanh tiêu đề; nút OCR (chỉ chạy khi bấm), Tạm dừng/Tiếp tục, chọn lõi 1/2/3, Reset. Exe tự chạy `python overlay_engine.py` (engine Python, giao thức JSON từng dòng trên stdin/stdout) — logic coach vẫn ở Python. Giọng đọc mặc định do Rust phát (edge-tts vi-VN qua WSS mở sẵn + rodio, cache đĩa ở `%LOCALAPPDATA%\lol-coach\tts-cache`); `LOL_COACH_TTS=python` để dùng lại TTSEngine Python. Biến khác: `LOL_COACH_PYTHON` (đường dẫn python), `LOL_COACH_DIR` (thư mục chứa `overlay_engine.py`). Log ISO ở `~/lol_coach_logs/overlay_rs.log` và `overlay_engine.log`. `overlay.py` (tkinter) vẫn giữ làm dự phòng.

Cách hoạt động (không đụng GPU/FPS của game): overlay vẽ bằng CPU (egui + `src/raster.rs`) rồi đẩy bằng `UpdateLayeredWindow`, chỉ vẽ lại khi có thay đổi (rảnh 0 khung/giây, tối đa 30), tiến trình và engine ở ưu tiên BELOW_NORMAL. Cửa sổ luôn click-through: chuột phải/giữa/lăn và chuột trái ngoài header luôn xuống game; chỉ chuột trái trên header (kéo thả, các nút) do overlay nhận qua hook `WH_MOUSE_LL`. Overlay bị loại khỏi chụp/quay/chia sẻ màn hình (`WDA_EXCLUDEFROMCAPTURE`, lỗi thì log và rơi về `WDA_MONITOR`), không hiện trên taskbar/Alt-Tab, không cướp focus. Tên đồ/tướng/mục tiêu/phép trong tip được tô màu và chữ to hơn (engine gửi `parts`, xem `tip_spans.py`; màu và cỡ chữ là hằng số đầu `src/main.rs`).

Cấu hình `overlay_config.json` (cạnh `overlay_engine.py`, mọi khóa tùy chọn): `{"bg_alpha": 0.78, "font_tip": 18, "font_entity": 21, "header_requires_ctrl": false}`; nút ◐−/◐+ trên header chỉnh độ đục nền và ghi vào file này; `header_requires_ctrl: true` thì header chỉ nhận chuột trái khi giữ Ctrl.

Tự kiểm (CHỈ chạy khi đã tắt game, đừng chạm chuột ~15-18 s; script tự từ chối nếu League đang chạy):

```bash
cd overlay-rs && cargo build --release && cargo build --release --example fpsgame
python tools/selftest_overlay.py      # in bảng PASS/FAIL, mã thoát 0 = tất cả PASS
```

Gồm: FPS của `fpsgame` (tải GPU thử, cửa sổ 640x360 ở góc) khi không/có overlay (PASS nếu tụt < 2%), CPU/GPU của overlay + engine giả, ảnh chụp BitBlt vùng overlay phải chỉ thấy nền thử, chuột phải/giữa/lăn trên header và log phải xuống cửa sổ thử, chuột trái trên header không lọt xuống và kéo được overlay, đếm chớp trên 20 khung (bản thứ hai chạy với `LOL_COACH_ALLOW_CAPTURE=1`, cờ chỉ dùng để debug).

Build trên máy không có MSVC: `overlay-rs/rust-toolchain.toml` chọn toolchain GNU, `.cargo/config.toml` dùng llvm-mingw (`C:\llvm-mingw\bin` trong PATH) và shim libgcc ở `.cargo/mingw-shim` (tạo lại bằng `.cargo/make-shim.sh`).

Đo độ trễ: `python bench_latency.py` (Python) và `lol-coach-overlay.exe --bench-tts 8` (Rust, build `--features console` để thấy output).
