# lol-coach

Coach Liên Minh Huyền Thoại realtime, **100% Rust**: engine chạy trong tiến trình overlay (Tauri 2 + React), không còn Python. Đọc Riot Live Client Data API (`127.0.0.1:2999`) và LCU local, đọc tip bằng TTS tiếng Việt cục bộ (Piper). Không đọc bộ nhớ game (Vanguard).

## Cấu trúc

- `coach-rs/` — workspace Rust: `app` (binary engine), `crates/core`, `api`, `ddragon`, `knowledge`, `draft`, `aram`, `coach`, `tts`, `log`, `ui`.
- `coach-rs/overlay-tauri/` — overlay Tauri + React/TS: 3 cửa sổ (hình tròn trạng thái, log tip, dải thẻ lõi ARAM Mayhem).
- `coach-rs/docs/MIGRATION.md` — bản đồ port từ Python sang Rust (giữ làm tham chiếu hành vi).
- `coach-rs/overlay-tauri/docs/` — design reference Apple + taste skill dùng cho giao diện.
- `overlay_config.json` — cấu hình overlay (vị trí, độ đục, kích thước thẻ lõi...).

## Build và chạy

Cách nhanh: nhấp đúp **`build.bat`** ở thư mục gốc — build bản release, xong tự mở thư mục chứa exe (nếu đang trong trận thì script từ chối và báo).

Hoặc chạy tay:

```powershell
powershell -ExecutionPolicy Bypass -File coach-rs\overlay-tauri\tools\build.ps1        # release
powershell -ExecutionPolicy Bypass -File coach-rs\overlay-tauri\tools\build.ps1 -Test  # test cầu nối engine <-> giao diện
```

Exe: `coach-rs\overlay-tauri\src-tauri\target\release\lol-coach-overlay-tauri.exe`.

Chạy thử giao diện khi không có game: đặt `LOL_COACH_DEMO=1` (thêm `LOL_COACH_ALLOW_CAPTURE=1` nếu cần chụp màn hình để xem).

Test engine: `cd coach-rs && cargo test -p lc-coach`.

## Lưu ý

- KHÔNG build/benchmark khi `League of Legends.exe` đang chạy — script build tự chặn; game luôn được ưu tiên CPU.
- Toolchain GNU + linker llvm-mingw (`C:\llvm-mingw\bin` trong PATH); shim libgcc ở `coach-rs/.cargo/mingw-shim` (tạo lại bằng `coach-rs/.cargo/make-shim.sh`).
- Log ISO: `~/lol_coach_logs/`. TTS: `%LOCALAPPDATA%\lol-coach\tts-models`.
- Python cũ (engine + test) đã được bỏ ngày 2026-12-02; lịch sử git vẫn giữ để tham chiếu hành vi.
