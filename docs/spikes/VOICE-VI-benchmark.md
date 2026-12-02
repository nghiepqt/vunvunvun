# Vietnamese On-Device Voice Transcription Benchmark (`whisper.cpp`)

**Phase:** `PHASE-03-capture.md` §2 (Voice capture)  
**Target OS:** Windows 10 22H2 and Windows 11 (x64)  
**Measured Results:** See [`VOICE-VI-benchmark-results.md`](./VOICE-VI-benchmark-results.md)

## 1. Sidecar & Model Layout

`ef_sidecar::WhisperConfig::discover` looks for `whisper-cli.exe` and models in the following order:

1. Executable:
   - `VUN_WHISPER_BIN` (if set)
   - `<exe_dir>\whisper-cli.exe`
   - `%LOCALAPPDATA%\EfAssistant-Dev\models\whisper\whisper-cli.exe` (or MSIX `LocalFolder\models\whisper\whisper-cli.exe`)
2. Model (first existing file wins):
   - `VUN_WHISPER_MODEL` (if set)
   - `ggml-large-v3-turbo-q4_0.bin` (recommended default after benchmark)
   - `ggml-large-v3-turbo.bin`
   - `ggml-phowhisper-medium.bin`
   - `ggml-phowhisper-base.bin`
3. Default sidecar flags & optional runtime tuning env overrides:
   - Default CLI flags: `--threads <4..=8> --beam-size 1 --best-of 1` plus dynamic `--audio-ctx` scaled to recorded WAV duration (`< 20s`), and automatic 200 ms-padded silence trimming before transcription.
   - `VUN_WHISPER_THREADS` (clamped `1..=16`; default clamps `available_parallelism` to `4..=8`)
   - `VUN_WHISPER_GREEDY` (`0` / `false` / `off` disables `--beam-size 1 --best-of 1`; enabled by default)
   - `VUN_WHISPER_AUDIO_CTX` (clamped `64..=1500` to force a fixed encoder window, or `0` / `off` to disable dynamic `--audio-ctx`)
   - **GPU acceleration (optional):** Swapping in a Vulkan-enabled `whisper-cli.exe` build automatically offloads inference on AMD, Intel, or NVIDIA GPUs with zero code changes.

## 2. Candidate Models to Compare

| Model file | Approx. disk size | Notes |
| --- | --- | --- |
| `ggml-phowhisper-medium.bin` | ~1.5 GB (F16) / ~500 MB (Q5) | Fine-tuned specifically on Vietnamese speech; strong diacritics on accented & regional speech. |
| `ggml-large-v3-turbo-q4_0.bin` | ~475 MB | Strong multilingual accuracy (`vi` + `en` code-switching), fast CPU inference. |

## 3. Reproducible PowerShell Benchmark Script

Prepare 5–10 16 kHz mono PCM16 `.wav` clips (5–10 seconds each, including Vietnamese diacritics and mixed Vietnamese/English work terms such as `"Gọi nha sĩ chiều thứ năm"`, `"Review PR trước 4 giờ chiều"`), then run:

```powershell
$WhisperCli = "$env:LOCALAPPDATA\EfAssistant-Dev\models\whisper\whisper-cli.exe"
$SamplesDir = ".\test_audio_vi"
$Models = @(
    "$env:LOCALAPPDATA\EfAssistant-Dev\models\whisper\ggml-phowhisper-medium.bin",
    "$env:LOCALAPPDATA\EfAssistant-Dev\models\whisper\ggml-large-v3-turbo-q4_0.bin"
)

foreach ($model in $Models) {
    if (-not (Test-Path $model)) {
        Write-Warning "Skipping missing model: $model"
        continue
    }
    Write-Host "`n=== Model: $(Split-Path $model -Leaf) ==="
    foreach ($wav in Get-ChildItem $SamplesDir -Filter *.wav) {
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        $out = & $WhisperCli --model $model --file $wav.FullName --language vi --no-timestamps --no-prints
        $sw.Stop()
        Write-Host "$($wav.Name) | $($sw.ElapsedMilliseconds) ms | $($out -join ' ')"
    }
}
```

## 4. Acceptance Checks on Windows

- **Diacritic accuracy:** Verify tone marks (`hỏi`, `ngã`, `nặng`, `sắc`, `huyền`) and code-switched technical terms across both models before choosing the default bundled model size.
- **Peak memory:** Monitor `whisper-cli.exe` Working Set under `JobObject` (`DEFAULT_WHISPER_MEMORY_LIMIT_MB = 1536` MB).
- **Silent mic degradation:** Disable Microphone access for desktop apps in Windows Privacy Settings, trigger `Ctrl+Alt+Space` or click `Voice (Ctrl+M)` / `Voice capture`, and confirm Vun opens/stays in text mode with **zero** error dialogs.
- **Audio cleanup:** Verify `%LOCALAPPDATA%\EfAssistant-Dev\temp\voice-*.wav` is deleted after successful transcription when `Keep recorded voice audio after transcription` is off, and retained when opted in.
