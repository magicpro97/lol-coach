# lol-coach

Coach Liên Minh Huyền Thoại realtime: đọc Riot Live Client Data API (`127.0.0.1:2999`) và gọi tên tiếng Việt bằng `edge-tts`, tip theo tướng, macro theo giai đoạn, cảnh báo chết dồn cụm / vàng chưa tiêu / tầm nhìn, gợi ý pick tướng qua LCU API. Tổng kết sau trận lưu trong `~/lol_coach_logs/`.

## Chạy

```bash
python lol_coach.py          # chờ trận, coach realtime
python lol_coach.py --test   # self-test (mock payload, không cần game)
```

Chỉ dùng thư viện chuẩn + `edge-tts` CLI + `ffplay`. Không đọc bộ nhớ game (Vanguard) — chỉ Live Client API và LCU local.
