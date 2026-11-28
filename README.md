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
