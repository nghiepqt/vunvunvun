# Quy trình Kiểm thử trên Windows — Phase 03 (Capture)

**Nhánh áp dụng:** `feat/phase-03-capture`  
**Tài liệu liên quan:**
- [`agent-docs/phases/PHASE-03-capture.md`](../../agent-docs/phases/PHASE-03-capture.md)
- [`docs/spikes/SPIKE-W1-W2-verification.md`](../spikes/SPIKE-W1-W2-verification.md) (checklist nền từ Phase 02)
- [`docs/spikes/VOICE-VI-benchmark.md`](../spikes/VOICE-VI-benchmark.md) & [`docs/spikes/VOICE-VI-benchmark-results.md`](../spikes/VOICE-VI-benchmark-results.md)

Tài liệu này hướng dẫn từng bước build, chạy và nghiệm thu toàn bộ **Phase 03 – Capture** trên máy Windows 10 22H2 hoặc Windows 11 (nơi các thành phần Win32 như `MSFTEDIT_CLASS` RichEdit, WASAPI 16 kHz, clipboard/drag-drop ảnh, WebView2 tạm thời, `whisper-cli.exe` và NVDA/Narrator chạy thực tế).

---

## 0. Chuẩn bị môi trường Windows

### Phần mềm & công cụ bắt buộc
1. **Rust MSVC toolchain + Visual Studio Build Tools** (`x86_64-pc-windows-msvc` hoặc `aarch64-pc-windows-msvc`), Python 3.x (`build/check_policy.py`), Microsoft Edge WebView2 Runtime (thường có sẵn trên Win 10/11).
2. **Bộ gõ tiếng Việt:** Cài ít nhất **Unikey**, **EVKey**, hoặc **Windows Vietnamese Telex**.
3. **Trình đọc màn hình:** **NVDA** (khuyên dùng bản mới nhất) và **Windows Narrator** (`Win+Ctrl+Enter`).
4. **Sidecar & mô hình giọng nói (tùy chọn cho bài test 4C — app vẫn phải chạy bình thường khi KHÔNG có):**
   - Thư mục mặc định: `%LOCALAPPDATA%\EfAssistant-Dev\models\whisper\`
   - Tệp thực thi: `whisper-cli.exe` (có thể dùng bản CPU hoặc bản build bật Vulkan GPU; hoặc đặt cạnh `vun.exe` / trỏ bằng biến môi trường `VUN_WHISPER_BIN`).
   - Mô hình khuyến nghị: `ggml-large-v3-turbo-q4_0.bin` (ưu tiên số 1; dự phòng: `ggml-large-v3-turbo.bin`, `ggml-phowhisper-medium.bin`, `ggml-phowhisper-base.bin`; hoặc trỏ bằng `VUN_WHISPER_MODEL`).

---

## 1. Kiểm tra tự động & Build bản Windows

Mở PowerShell tại thư mục gốc repo sau khi `git pull` / `git checkout feat/phase-03-capture`:

```powershell
# 1. Chính sách, từ vựng, tương phản WCAG AA, cô lập op_log, manifest
python .\build\check_policy.py

# 2. Format, Clippy nghiêm ngặt và toàn bộ unit/integration tests trên Windows
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 3. Build bản release ứng dụng chính
cargo build --release -p ef-app
```

**Chạy ứng dụng ở chế độ đo probe (để ghi latency F1 & RAM WebView2 vào log):**

```powershell
.\target\release\vun.exe --spike-w2-probe
```

Theo dõi log trực tiếp ở một cửa sổ PowerShell khác:

```powershell
$LogDir = "$env:LOCALAPPDATA\EfAssistant-Dev\logs"
Get-Content (Get-ChildItem $LogDir -Filter "vun.log.*" | Sort-Object LastWriteTime -Descending | Select-Object -First 1).FullName -Wait -Tail 30
```

> **Mẹo kiểm thử offline:** Khi kiểm tra tiêu chí *"Capture succeeds with network off"*, tắt Wi-Fi / bật Airplane Mode trước khi chạy các mục 2, 3, 4B, 5.

---

## 2. Kiểm thử Text Capture (F1 Overlay)

- [ ] **Đánh thức nguội (`< 150 ms`):** Để Vun chạy nền ở khay hệ thống > 10 phút (hoặc vừa khởi động ở chế độ khay), bấm `Ctrl+Shift+Space`. Kiểm tra `vun.log.*` thấy `wake_latency_ms` và `within_budget=true` (`< 150 ms`).
- [ ] **Hiển thị Dark/Light & Placeholder:**
  - Thử bật Windows Dark mode (hoặc đổi theme trong Workspace `Appearance theme`) rồi mở F1 (`Ctrl+Shift+Space`).
  - Xác nhận dòng gợi ý mờ (`What's on your mind?...`) hiện đúng, gõ chữ vào thấy màu chữ tương phản rõ trên nền tối lẫn nền sáng, chữ mờ tự biến mất ngay khi bắt đầu gõ/chuyển thành văn bản thật và **không** bị gửi nhầm thành nội dung khi nhấn `Enter` lúc ô trống.
- [ ] **Bộ gõ tiếng Việt (Unikey / EVKey / Windows Telex):**
  - Gõ câu có đủ 5 thanh điệu và ký tự dài: `"Gọi nha sĩ chiều thứ năm — mang sổ khám & thẻ BHYT, đừng quên!"`
  - Dùng `Shift+Enter` để xuống dòng thứ hai: `"Review PR trước 16h30"`.
  - Xác nhận không rơi dấu, không nuốt ký tự đầu câu.
- [ ] **Lưu tức thì & trả focus:**
  - Đang đặt con trỏ gõ trong Notepad hoặc VS Code → bấm `Ctrl+Shift+Space` → gõ nội dung → bấm `Enter` → gõ tiếp `"abc"` **không cần click chuột**.
  - **Đạt:** Cửa sổ F1 đóng ngay, chữ `"abc"` đi thẳng vào Notepad/VS Code, dữ liệu được lưu vào Inbox dưới 5 giây không hỏi thêm trường nào.
- [ ] **Hủy bằng `Esc`:** Mở F1, gõ vài chữ, bấm `Esc` → F1 đóng lại, trả focus về app trước đó, Inbox **không** thêm mục nào.
- [ ] **Tôn trọng `Affect::Minimal` / Reduced Motion:**
  - Bật *Reduced Motion* trong Windows Accessibility (`Visual effects > Animation effects = Off`) hoặc `MotionLevel::None` → khi bấm `Enter` lưu ở F1, overlay đóng ngay tức thì (bỏ qua nhịp nháy viền ~90 ms); khi tắt Reduced Motion (và `motion != none`), chỉ nháy viền nhấn nhẹ ~90 ms. Riêng `Affect::Minimal` còn ẩn mọi thông báo trạng thái phụ (chỉ giữ viền pulse nhẹ nếu motion bật, không toast, không âm thanh, không modal).

---

## 3. Kiểm thử Image Capture (Clipboard & Kéo-thả)

- [ ] **Dán ảnh chụp màn hình (`Win+Shift+S` / `CF_DIBV5` / `CF_PNG`):**
  1. Dùng `Win+Shift+S` chụp một vùng màn hình vào clipboard.
  2. Mở F1 (`Ctrl+Shift+Space`) → (tùy chọn) gõ chú thích ngắn vào ô nhập **trước**, rồi bấm `Ctrl+V`.
  3. **Đạt:** `Ctrl+V` khi có ảnh trên clipboard sẽ lưu và đóng F1 ngay lập tức (không cần bấm thêm `Enter`), tạo 1 mục `inbox_item` (`source = image`), ảnh được lưu thành `.png` hợp lệ trong `%LOCALAPPDATA%\EfAssistant-Dev\attachments\`. Mở file ảnh trong `attachments\` bằng Photos để kiểm tra màu sắc không bị đảo kênh đỏ/xanh hoặc lật ngược.
- [ ] **Dán tệp ảnh từ File Explorer (`Ctrl+C` file `.png`/`.jpg` → `CF_HDROP`):**
  1. Copy một hoặc nhiều file ảnh trong Explorer → mở F1 → `Ctrl+V`.
  2. **Đạt:** F1 lưu ngay và đóng overlay; mỗi ảnh được sao lưu vào `attachments\` và tạo mục Inbox tương ứng.
- [ ] **Kéo-thả tệp ảnh (`WM_DROPFILES`):**
  1. Mở F1 (có thể gõ chú thích trước nếu muốn), kéo một file `.png`/`.jpg`/`.webp` từ Explorer thả thẳng vào cửa sổ F1.
  2. Xác nhận F1 nhận ảnh, lưu ngay vào `attachments\` và đóng overlay; tệp không ảnh (`.txt`, `.exe`) bị bỏ qua an toàn không treo app.

---

## 4. Kiểm thử Voice Capture & On-Device STT (`whisper.cpp`)

### 4A. Không có mic hoặc bị từ chối quyền Micro (Bắt buộc im lặng, không lỗi)
1. Vào **Windows Settings → Privacy & security → Microphone**, tắt quyền truy cập micro cho desktop apps (hoặc rút micro).
2. Kích hoạt Voice Capture qua **cả 4 đường**:
   - Phím tắt toàn cục `Ctrl+Alt+Space`
   - Menu khay hệ thống → `Quick voice capture`
   - Nút `Voice (Ctrl+M)` (hoặc nhấn `Ctrl+M`) ngay trên cửa sổ F1
   - Nút `Voice capture` trên thanh công cụ Workspace
3. **Đạt:** Không hiện bất kỳ hộp thoại lỗi/popup nào; F1 chuyển/mở thẳng về chế độ nhập chữ bình thường và con trỏ nằm trong ô nhập. Log chỉ ghi mức `info` (`Voice capture degraded silently to text input`).

### 4B. Đang có mic nhưng CHƯA cài model `whisper.cpp` (Offline / Zero-model)
1. Đảm bảo thư mục `%LOCALAPPDATA%\EfAssistant-Dev\models\whisper\` trống (hoặc đổi tên tạm).
2. Bấm `Ctrl+Alt+Space` → nói khoảng 3–4 giây → bấm `Enter` (hoặc nút `Save voice (Enter)`).
3. **Đạt:**
   - Khi vừa mở Voice mode: giao diện hiện trạng thái đang ghi âm (`Listening...`).
   - Sau khi `Enter`: tạo mục Inbox fallback (`Voice note saved locally...`, `source = voice`), và file `%LOCALAPPDATA%\EfAssistant-Dev\temp\voice-*.wav` **được giữ lại** trên đĩa (không tự xóa khi chưa transcribe).
   - Bấm `Ctrl+Alt+Space` rồi nhấn `Esc`: hủy ghi âm, file tạm **không** bị giữ lại.

### 4C. Đã cài `whisper-cli.exe` + `ggml-large-v3-turbo-q4_0.bin`
1. Bật lại Micro; đặt `whisper-cli.exe` và `ggml-large-v3-turbo-q4_0.bin` vào `%LOCALAPPDATA%\EfAssistant-Dev\models\whisper\`.
2. Khởi động lại Vun (mở Workspace để kiểm tra Settings hiển thị `Local voice transcription is ready.`).
3. **Test cắt khoảng lặng, nhận diện đa ngôn ngữ (`--language auto`) & tốc độ:**
   - Để nguyên giao diện tiếng Anh mặc định (`English`) hoặc chuyển sang `Tiếng Việt`, bấm `Ctrl+Alt+Space`, **chờ im lặng 2–3 giây**, nói rõ câu tiếng Việt pha tiếng Anh (ví dụ: `"Chiều nay họp team xong nhớ review PR và deploy lên staging trước năm giờ"`), **chờ thêm 2–3 giây rồi mới bấm `Enter`**.
   - **Đạt:** Tổng thời gian từ lúc bấm `Enter` đến khi mục xuất hiện trong Inbox nhanh và ổn định (~2–5 giây tùy CPU); âm đầu & thanh điệu cuối không bị cụt (nhờ padding 200 ms ở hai đầu và `--beam-size 1 --best-of 1` + `--audio-ctx` co động); nhận diện được tiếng Việt dù UI đang để tiếng Anh và **không** nháy cửa sổ console đen khi `whisper-cli.exe` chạy.
4. **Test xóa / giữ lại tệp WAV:**
   - Mặc định (`Keep recorded voice audio after transcription` đang **tắt**): sau khi chuyển chữ xong, kiểm tra `%LOCALAPPDATA%\EfAssistant-Dev\temp\` thấy file `voice-*.wav` **đã bị xóa**.
   - Bật checkbox `Keep recorded voice audio after transcription` trong Workspace Settings → ghi âm thêm 1 câu → kiểm tra `temp\voice-*.wav` **được giữ lại** sau khi transcribe.
5. **Test tinh chỉnh bằng biến môi trường (tùy chọn):**
   - `VUN_WHISPER_LANG=vi` (hoặc `en`): ép ngôn ngữ nhận diện thay cho `--language auto` mặc định.
   - `VUN_WHISPER_GREEDY=0`: tắt `--beam-size 1 --best-of 1` để quay lại beam search mặc định nếu muốn so sánh độ chính xác.
   - `VUN_WHISPER_AUDIO_CTX=0`: tắt tự co `--audio-ctx` động.
   - `VUN_WHISPER_THREADS=6`: ép số luồng CPU.
   - Thay `whisper-cli.exe` bằng bản build **Vulkan** nếu máy có GPU (AMD/Intel/NVIDIA) và đo lại độ trễ trong log.

---

## 5. Kiểm thử Hàng đợi nền & Minimal Inbox View (WebView2)

1. **Thứ tự mới-nhất-trước & `raw_text` nguyên văn:**
   - Mở Workspace từ khay hệ thống (`Open workspace`).
   - Kiểm tra khối **Inbox**: các mục mới tạo ở Bước 2, 3, 4 hiện theo thứ tự **mới nhất ở trên cùng**.
   - Kiểm tra mục nhiều dòng ở Bước 2 giữ nguyên xuống dòng, hiển thị thời gian tạo cục bộ, có **nhãn chữ** phân biệt nguồn (`Text` / `Voice` / `Image`) và trạng thái (`Saved locally` / `Waiting for consent`), không dùng mỗi màu sắc để biểu thị thông tin.
2. **Hàng đợi nền (`pending` → `pending_consent`):**
   - Trong cấu hình mặc định (`CloudAiMode::AskEachTime`, chưa bật AI cục bộ T1): ngay sau khi ghi nhanh, không có popup nào tự bật đè lên công việc hiện tại.
   - Khi mở lại Workspace: các mục vừa ghi hiển thị trạng thái `Waiting for consent` và có thanh thông báo gom nhóm ở đầu Inbox (`... waiting for cloud structuring permission...`). Bấm `Dismiss` → thanh thông báo ẩn gọn.
3. **Xóa mềm & Khôi phục (Tombstone qua `OpLog::apply`):**
   - Bấm nút **Delete** ở một mục trong Inbox → mục đó biến mất khỏi danh sách chính, số đếm giảm đi 1, mục **Recently deleted** tự mở ra ngay bên dưới.
   - Đóng Workspace, mở lại Workspace → kiểm tra mục vừa xóa vẫn nằm trong **Recently deleted** (đã ghi xuống SQLite + `op_log`).
   - Bấm **Restore** → mục quay lại đúng vị trí theo `created_at` trong danh sách Inbox chính, phần **Recently deleted** tự ẩn khi trống.
4. **Đổi ngôn ngữ, giao diện & thu phóng:**
   - Chuyển **Language** giữa `English` và `Tiếng Việt` → toàn bộ nhãn Inbox, nút `Delete`/`Xóa`, `Restore`/`Khôi phục`, banner đồng ý, F1 capture copy đổi tương ứng.
   - Chuyển lần lượt cả 4 theme (`Standard Light`, `Standard Dark`, `Muted Light`, `Muted Dark`) và phóng to WebView2 (`Ctrl + +` lên **200%**) → chữ dễ đọc, không vỡ bố cục, không tràn ngang, viền focus (`Tab`) thấy rõ.
5. **Giải phóng Ephemeral WebView2:**
   - Đóng cửa sổ Workspace về khay hệ thống (`Alt+F4` hoặc nút `X`), lặp lại mở/đóng 5 lần.
   - Mở **Task Manager / Details** → xác nhận các tiến trình `msedgewebview2.exe` của Vun tự tắt hết sau khi đóng cửa sổ và `vun.exe` trở về mức RAM nền thấp (`< 40 MB`, hoặc xem log `Spike W2 probe: WebView2 closed & destroyed`).

---

## 6. Kiểm thử Accessibility với NVDA & Windows Narrator

Thực hiện hoàn toàn bằng **bàn phím** (không dùng chuột) trong khi bật NVDA hoặc Narrator:

- [ ] **F1 Capture (Text & Voice):**
  - Bấm `Ctrl+Shift+Space` → nghe đọc nhãn ô nhập (`Capture thought` / `Ô ghi nhanh ý nghĩ`) và nội dung đã gõ qua UIA `ITextProvider`.
  - Nhấn `Tab` → focus di chuyển giữa ô nhập và nút `Voice (Ctrl+M)` có viền focus rõ; nhấn `Space`/`Enter` trên nút Voice hoặc `Ctrl+M` từ ô nhập để bật Voice mode.
  - Khi bật Voice mode, NVDA/Narrator tự đọc thông báo thay đổi trạng thái (live region `LiveSetting = Polite` gắn trên dòng gợi ý của F1) và đổi tên nút thành `Save voice (Enter)`.
  - Đang ở Voice mode, nhấn `Enter` để lưu hoặc `Tab` / `Esc` để hủy; focus trả về đúng ứng dụng nền.
- [ ] **Workspace Minimal Inbox (WebView2):**
  - Nhấn `Tab` duyệt qua thanh topbar (`Open quick capture`, `Voice capture`, `Preview gentle check-in`), banner `Dismiss` (nếu có), từng nút `Delete` (kiểm tra screen reader đọc rõ cả nội dung trích trước trong `aria-label`), mục `Recently deleted` (`Enter`/`Space` để mở/đóng), và nút `Restore`.
  - Khi bấm `Delete` hoặc `Restore`, vùng `#status-announcement` (`role="status"`, `aria-live="polite"`) đọc xác nhận nhẹ nhàng.

---

## 7. Ghi chú kiểm thử bản đóng gói MSIX (tùy chọn trong Phase 03, bắt buộc trước Alpha)

- Sideload `Vun_x64.msix` (hoặc build bằng `packaging/msix/AppxManifest.xml` đã khai báo `<DeviceCapability Name="microphone" />`).
- Chạy lại mục **2 (Focus + IME)**, **4A (Tắt quyền Micro trong Windows Privacy Settings cho packaged app)**, **4C (Voice + xóa file WAV trong `LocalFolder\temp\`)**, và **5 (WebView2 teardown)**.

---

## Bảng ghi kết quả kiểm thử (mẫu điền tay)

| Hạng mục | Máy / OS (Win10/Win11, DPI) | Kết quả (`Đạt` / `Lỗi`) | Số liệu đo / Ghi chú |
| --- | --- | --- | --- |
| 1. `check_policy.py` + `cargo test` | | | |
| 2. F1 Text Capture (`< 150 ms` + IME + focus) | | | `wake_latency_ms`: |
| 3. F1 Image Capture (`Win+Shift+S` + kéo thả) | | | |
| 4A. Mic bị chặn -> tự về Text (0 popup) | | | |
| 4B. Offline không model -> giữ WAV fallback | | | |
| 4C. `whisper.cpp` (`large-v3-turbo-q4_0` + silence trim) | | | Latency TB: |
| 5. Minimal Inbox + Queue + Delete/Restore + WebView2 RAM | | | RAM sau đóng: |
| 6. NVDA + Narrator + Keyboard-only | | | |
