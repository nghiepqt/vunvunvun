# Vietnamese On-Device Voice Transcription Benchmark Results

- **Date:** 2026-12-01
- **Phase:** `PHASE-03-capture.md` §2 (Voice capture)
- **Methodology:** [`VOICE-VI-benchmark.md`](./VOICE-VI-benchmark.md)
- **Sidecar:** `whisper.cpp` `b5907` (`whisper-cli.exe`, CPU, default `-t 4`)
- **CLI flags:** `--language vi --no-timestamps --no-prints`
- **Dataset:** 10 Vietnamese + code-switching WAV clips (`test_audio_vi/Voice1.wav` – `Voice10.wav`)

## 1. Summary Comparison

| Metric | `ggml-phowhisper-medium.bin` (Q5_0) | `ggml-large-v3-turbo-q4_0.bin` |
| --- | --- | --- |
| **Disk size** | 514.23 MB | 452.03 MB |
| **Avg latency / clip** | 10,269 ms (~10.27 s) | **6,661 ms (~6.66 s)** |
| **Min / Max latency** | 9,848 ms / 10,723 ms | **6,304 ms / 7,304 ms** |
| **Avg / Max Peak RAM** | 1,140.5 MB / 1,141.5 MB | **725.8 MB / 726.6 MB** |
| **JobObject limit (`1536 MB`)** | Pass | Pass |
| **Vietnamese diacritics** | Very strong on pure Vietnamese | Good overall; occasional tone mark slips (`nhà sĩ`, `kéo lại`, `nhanh chính`) |
| **EN/VI code-switching** | Weak (phoneticizes English terms into Vietnamese) | **Strong** (`PR`, `merge`, `staging`, `deploy`, `production`, `PDF`, `query`, `user`, `API`, `dataset`, `cloud`, `budget`) |
| **Formatting / casing** | All lowercase, minimal punctuation | Sentence casing, proper acronyms (`PDF`, `PR`, `API`) |

## 2. Per-Sample Results

### `Voice1.wav` — Personal reminder & tone marks
- **Reference:** Nhớ gọi điện đặt lịch khám nha sĩ vào lúc ba giờ chiều thứ năm tuần này kẻo lại quên mất.
- **`ggml-phowhisper-medium.bin`** (`9,954 ms`, `1,140.2 MB`):
  > nhớ gọi điện đặt lịch khám nha sĩ vào lúc ba giờ chiều thứ năm tuần này kẻo lại quên mất.
- **`ggml-large-v3-turbo-q4_0.bin`** (`7,304 ms`, `725.8 MB`):
  > Nhớ gọi điện đặt lịch khám nhà sĩ vào lúc 3 giờ chiều thứ 5 tuần này kéo lại quên mất.

### `Voice2.wav` — Git / PR
- **Reference:** Mọi người tranh thủ review giúp mình cái PR mới tạo trước bốn giờ chiều nay để kịp merge vào nhánh chính nhé.
- **`ggml-phowhisper-medium.bin`** (`10,140 ms`, `1,139.9 MB`):
  > mọi người tranh thủ review rút mình cái pi o mới tạo trước bốn giờ chiều nay để kịp mất vào nhánh chính nhé.
- **`ggml-large-v3-turbo-q4_0.bin`** (`6,693 ms`, `725.7 MB`):
  > Mọi người tranh thủ review giúp mình cái PR mới tạo trước 4 giờ chiều nay để kịp merge vào nhanh chính nhé.

### `Voice3.wav` — Team meeting & Sprint
- **Reference:** Sáng mai team mình sẽ họp daily standup lúc chín giờ rưỡi để cập nhật tiến độ sprint hiện tại.
- **`ggml-phowhisper-medium.bin`** (`9,848 ms`, `1,139.8 MB`):
  > sáng mai tin mình sẽ họp tele startup lúc chín giờ rưỡi để cập nhật tiến độ trim hiện tại.
- **`ggml-large-v3-turbo-q4_0.bin`** (`6,304 ms`, `725.4 MB`):
  > Sáng mai team mình sẽ học Daily Stand Up lúc 9 giờ rưỡi để cập nhật tiến đô Spring hiện tại.

### `Voice4.wav` — Bug / Deploy
- **Reference:** Hệ thống vừa báo lỗi timeout trên môi trường staging, chắc phải kiểm tra lại log trước khi deploy lên production.
- **`ggml-phowhisper-medium.bin`** (`10,723 ms`, `1,140.3 MB`):
  > hệ thống vừa báo lỗi tham lam trên môi trường tây sinh sẽ phải kiểm tra lại lúc trước khi de lòi lên pp.
- **`ggml-large-v3-turbo-q4_0.bin`** (`7,152 ms`, `726.0 MB`):
  > Hệ thống vừa bào lỗi tham out trên môi trường staging sẽ phải kiểm tra lại lúc trước khi deploy lên production.

### `Voice5.wav` — Slides / PDF / Deadline
- **Reference:** Tối nay tôi cần hoàn thiện nốt phần slide thuyết trình và gửi file PDF cho khách hàng trước deadline.
- **`ggml-phowhisper-medium.bin`** (`10,404 ms`, `1,141.1 MB`):
  > tối nay tôi cần hoàn thiện nốt phần slide thuyết trình và gửi file pd f cho khách hàng trước deadline.
- **`ggml-large-v3-turbo-q4_0.bin`** (`6,365 ms`, `725.5 MB`):
  > Tối nay tôi cần hoàn thiện nốt phần slide thuyết trình và gửi file PDF cho khách hàng trước deadline.

### `Voice6.wav` — API / Database
- **Reference:** Đoạn query này đang chạy hơi chậm, bạn thử đánh thêm index cho bảng user hoặc tối ưu lại API xem sao.
- **`ggml-phowhisper-medium.bin`** (`10,386 ms`, `1,140.9 MB`):
  > đoạn qty này đang chạy hơi cho bạn thử đánh thêm index cho bằng nhiều giờ hoặc tối ưu lại api xem sao.
- **`ggml-large-v3-turbo-q4_0.bin`** (`6,915 ms`, `726.6 MB`):
  > Đoạn query này đang chạy hơi chập. Bạn thử đánh type index cho bảng user hoặc tôi đưa lại API xem sao.

### `Voice7.wav` — Schedule / Remote work
- **Reference:** Chiều nay trời dự báo có mưa lớn nên mình sẽ làm việc remote ở nhà thay vì lên văn phòng.
- **`ggml-phowhisper-medium.bin`** (`9,864 ms`, `1,140.1 MB`):
  > chiều nay trời dự báo có mưa lớn nên mình sẽ làm việc remote ở nhà thay vì lên văn phòng.
- **`ggml-large-v3-turbo-q4_0.bin`** (`6,367 ms`, `725.6 MB`):
  > Chiều nay trời dự bào có mưa lớn nên mình sẽ làm việc remote ở nhà thay vì lên văn phòng.

### `Voice8.wav` — Jira / Ticket
- **Reference:** Anh vừa tạo thêm hai cái ticket mới trên Jira, em xem qua rồi ước lượng giúp anh thời gian hoàn thành nhé.
- **`ggml-phowhisper-medium.bin`** (`10,419 ms`, `1,140.3 MB`):
  > anh vừa tạo thêm hai cái thiết kịch mới trên chira em xem qua rồi ước được giúp anh thời gian hoàn thành nhé.
- **`ggml-large-v3-turbo-q4_0.bin`** (`6,505 ms`, `725.1 MB`):
  > Anh vừa tạo thêm hai cái thích kịch mới trên Chira, em xem qua rồi ước lượng giúp anh thời gian hoàn thành nhé.

### `Voice9.wav` — Dataset / Model training
- **Reference:** Bộ dataset này vẫn còn nhiều dữ liệu nhiễu nên mình phải chạy bước tiền xử lý kỹ hơn trước khi train model.
- **`ggml-phowhisper-medium.bin`** (`10,298 ms`, `1,140.7 MB`):
  > bộ data sếp này vẫn còn nhiều dữ liệu nhiễu nên mình phải chạy bước tiền xử lý kỹ hơn trước khi truyền model.
- **`ggml-large-v3-turbo-q4_0.bin`** (`6,415 ms`, `725.2 MB`):
  > Bộ dataset này vẫn còn nhiều dữ liệu nhiễu nên mình phải chạy bước tiền xử lý kỳ hơn trước khi trên model.

### `Voice10.wav` — Finance / Cloud / Budget *(speaker said "nhắc lại gửi")*
- **Reference:** Kế toán nhắc lại gửi hóa đơn thanh toán dịch vụ cloud tháng này để họ tổng hợp vào budget của quý bốn.
- **`ggml-phowhisper-medium.bin`** (`10,650 ms`, `1,141.5 MB`):
  > kế toán nhắc lại gửi hoá đơn thanh toán dịch vụ clow tháng này để họ tổng hợp vào bức xịt của quý bốn.
- **`ggml-large-v3-turbo-q4_0.bin`** (`6,594 ms`, `726.6 MB`):
  > Kế toán nhắc lại gửi hóa đơn thanh toán dịch vụ cloud tháng này để họ tổng hợp vào budget của quý 4.

## 3. Decision & Next Steps

1. **Recommended default model:** `ggml-large-v3-turbo-q4_0.bin`
   - Substantially better on Vietnamese + English technical terms (`PR`, `merge`, `staging`, `deploy`, `production`, `PDF`, `query`, `user`, `API`, `dataset`, `cloud`, `budget`).
   - ~35% faster (`~6.66 s` vs `~10.27 s`) and ~36% lower peak memory (`~726 MB` vs `~1,141 MB`).
   - Produces clean capitalization and punctuation suitable for `inbox_item.raw_text`.
2. **Optional opt-in:** Keep `ggml-phowhisper-medium.bin` as an opt-in choice for pure-Vietnamese dictation where tone mark fidelity outweighs English technical vocabulary.
3. **Latency follow-up:** With default `-t 4`, average transcription time is ~6.66 s (above the Phase 3 `< 5 s` end-to-end target). Benchmark higher thread counts (e.g. `-t 6` / `-t 8`) or GPU builds if available to bring latency under 5 s.
