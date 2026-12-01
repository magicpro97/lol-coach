# Đo chi phí overlay (FPS / CPU / GPU / RAM): trước và sau khi bật

**Chỉ chạy khi đã TẮT game.** Script tự dừng nếu thấy tiến trình `League*`.
Script không chụp màn hình, không mở cửa sổ toàn màn hình, không chạy benchmark GPU, không SendInput.

## 1. Đo tự động (≈ 35 s tổng, mỗi pha ≤ 15 s)

```powershell
cd C:\Users\xuanc\lol-coach\coach-rs\overlay-tauri
powershell -ExecutionPolicy Bypass -File tools\measure_fps.ps1
# so với overlay-rs cũ (cùng máy, cùng điều kiện):
powershell -ExecutionPolicy Bypass -File tools\measure_fps.ps1 -Exe ..\..\overlay-rs\target\release\lol-coach-overlay.exe
```

Các pha:

1. **TRƯỚC**: không có overlay. Lấy mẫu mỗi giây trong 12 s: CPU cả máy, CPU của `dwm.exe`, GPU engine 3D tổng.
2. **SAU**: script mở overlay (engine Python sẵn sàng thì hiện 1 tip), chờ 5 s, rồi lấy mẫu 12 s như trên. Pha này đo thêm
   CPU, GPU và RAM riêng (private working set) của cả cây tiến trình overlay: exe Tauri, `msedgewebview2.exe` và `python`.
3. Đóng overlay. Kết quả in ra màn hình và lưu vào `measure_<giờ ISO>.json`.

Tham số: `-Seconds 3..15` (mặc định 12), `-Exe <exe>`, `-PresentMon <đường dẫn PresentMon.exe>` (tuỳ chọn).

Script dùng lớp CIM `Win32_PerfFormattedData_*`, nên chạy được trên Windows tiếng Việt (tên counter của `Get-Counter` bị dịch theo ngôn ngữ).

## 2. Đọc kết quả, ngưỡng mong muốn

| Chỉ số | Mong muốn khi overlay rảnh |
|---|---|
| CPU overlay+con (tb) | < 0,5 % (không có vòng vẽ; WebView2 không có frame khi DOM đứng yên) |
| GPU overlay+con (tb) | ~0 % (có thể nhích lên khi tip mới xuất hiện) |
| CPU dwm (chênh trước/sau) | < 0,3 % |
| GPU 3D tổng (chênh trước/sau) | < 1 % |
| RAM riêng overlay+con | WebView2 thường 80–150 MB, Python engine cỡ 40–80 MB |

Nếu GPU hoặc CPU cao bất thường, thử tắt GPU cho WebView2: đặt `"webview_disable_gpu": true` trong `overlay_config.json`
(xem README: LOL_COACH_CONFIG / cạnh exe / ~/lol_coach_logs), rồi đo lại. **Cần nhìn xem nền còn trong suốt không.** Nếu nền thành đen hoặc trắng thì đặt lại `false`.

## 3. FPS thật (thủ công, an toàn)

FPS game tụt là do GPU bị chia sẻ, chủ yếu ở khâu DWM ghép cửa sổ. Hai cách đo:

* **Trong game (khuyên dùng):** vào chế độ Luyện tập, bật bộ đếm FPS của game (Ctrl+F). Ghi FPS trung bình trong khoảng 15 s
  khi tắt overlay, rồi bật overlay (`lol-coach-overlay-tauri.exe`) và ghi lại 15 s nữa. Overlay chỉ hiện khi chạy game ở chế độ
  **Cửa sổ không viền / Borderless**, vì toàn màn hình độc quyền thì mọi overlay đều bị che.
* **PresentMon (tuỳ chọn):** truyền `-PresentMon C:\duong\dan\PresentMon.exe`. Script đo nhịp khung hình của `dwm.exe`
  trong ≤ 10 s ở mỗi pha. Cờ dòng lệnh dùng theo PresentMon 2.x.

## 4. Gửi lại

Dán kết quả `Format-List` (hoặc file `measure_*.json`) cho coach / Claude để so sánh overlay-rs với overlay-tauri.
