# light-llm-serve

개인 PC용 GGUF 채팅 서버입니다. Rust가 OpenAI 호환 API, 요청 한도, 모델 로드와 퇴출을 관리하고, 별도 llama.cpp 프로세스가 추론합니다. 기본 주소는 `http://127.0.0.1:8040/v1`입니다.

## Windows GUI에서 실행

1. [Launch.cmd](Launch.cmd)를 더블클릭합니다. **런타임 ZIP 가져오기**에서 공식 Windows ZIP을 원래 파일 이름으로 선택합니다. CPU에서는 CPU ZIP을 사용하고, GPU를 쓰려면 Vulkan 또는 CUDA ZIP을 사용합니다. CUDA ZIP과 같은 폴더에 같은 릴리스의 `cudart-llama-*.zip`을 두면 실행기가 함께 가져옵니다. 실행기는 배포 ZIP을 자동 검증합니다. [llama.cpp 공식 릴리스](https://github.com/ggml-org/llama.cpp/releases)
2. **모델 추가**에서 가지고 있는 단일 파일 GGUF를 하나 이상 선택합니다. 모델 ID와 무결성 확인에 쓰는 SHA-256을 실행기가 자동으로 기록합니다. **모델 다운로드**에서는 아래 목록에서 여러 모델을 선택할 수 있습니다. 검증한 파일은 `models/`에 저장됩니다.
3. 모델을 선택하고 **편집**을 누르면 **하드웨어 및 메모리**와 **응답 생성** 설정을 바꿀 수 있습니다. 기본 실행 장치는 CPU이며, 채팅 템플릿은 모델에 맞게 선택합니다.
4. **설정 저장**을 누르면 읽기 쉬운 `serve.json`으로 저장됩니다. **서버 시작**을 누르고 OpenAI 호환 클라이언트에 화면의 API 주소, **API 키 복사**로 가져온 키, 사용할 모델 ID를 입력합니다. 테스트 파일이 있는 작업 폴더에서는 **테스트 설정 불러오기**로 `tiny` 모델을 실행할 수도 있습니다.

| 다운로드 모델 | 양자화 | GGUF 크기 |
| --- | --- | ---: |
| [Qwen3 4B](https://huggingface.co/bartowski/Qwen_Qwen3-4B-GGUF/blob/cb76885dc66d50759b207c5a48c4e78dfa00c638/Qwen_Qwen3-4B-IQ2_M.gguf) | IQ2_M | 1.51 GB |
| [DeepSeek R1 Distill Qwen 7B](https://huggingface.co/bartowski/DeepSeek-R1-Distill-Qwen-7B-GGUF/blob/361004151d4f4f6b446dc5e6d46fbf4422a80d5f/DeepSeek-R1-Distill-Qwen-7B-IQ2_M.gguf) | IQ2_M | 2.78 GB |
| [DeepSeek R1 0528 Qwen3 8B](https://huggingface.co/bartowski/deepseek-ai_DeepSeek-R1-0528-Qwen3-8B-GGUF/blob/75b8e3d4ecafa21b1f9a06209712f726d0ed77bc/deepseek-ai_DeepSeek-R1-0528-Qwen3-8B-IQ2_M.gguf) | IQ2_M | 3.05 GB |
| [Qwen3.5 9B](https://huggingface.co/unsloth/Qwen3.5-9B-GGUF/blob/3885219b6810b007914f3a7950a8d1b469d598a5/Qwen3.5-9B-UD-IQ2_M.gguf) | UD-IQ2_M | 3.65 GB |

다운로드 모델은 텍스트 채팅용으로 등록되며 기본값은 CPU와 2,048 토큰 컨텍스트입니다. 파일 크기와 512 MiB의 모델별 여유분이 서버 설정의 예산 안에 들어야 합니다. 표의 크기는 디스크에 저장되는 가중치 크기입니다. **편집**에서 장치, 컨텍스트, 스레드, KV 캐시와 채팅 템플릿을 조정할 수 있습니다.

## Windows PowerShell에서 실행

실행기의 **설정 저장**으로 만든 `serve.json`을 사용합니다. [serve.example.json](serve.example.json)에 모델 두 개와 설정 항목의 예가 있습니다. PowerShell에서 실행합니다.

```powershell
cargo build --release --locked
.\target\release\light-llm-serve.exe --check serve.json

$keyBytes = New-Object byte[] 32
$keyRandom = [Security.Cryptography.RandomNumberGenerator]::Create()
$keyRandom.GetBytes($keyBytes)
$keyRandom.Dispose()
$env:LIGHT_LLM_API_KEY = [BitConverter]::ToString($keyBytes).Replace('-', '').ToLowerInvariant()
Start-Process -WindowStyle Hidden -FilePath '.\target\release\light-llm-serve.exe' -ArgumentList 'serve.json'
```

서버가 시작되면 같은 PowerShell에서 호출할 수 있습니다. 클라이언트에는 같은 API 키를 전달합니다.

```powershell
$headers = @{ Authorization = "Bearer $env:LIGHT_LLM_API_KEY" }
$baseUrl = 'http://127.0.0.1:8040'
Invoke-RestMethod "$baseUrl/v1/models" -Headers $headers
$request = @{
    model = 'local-chat'
    messages = @(@{ role = 'user'; content = 'Explain what you can do in one sentence.' })
    max_tokens = 128
} | ConvertTo-Json -Depth 5
Invoke-RestMethod "$baseUrl/v1/chat/completions" -Method Post -Headers $headers -Body ([Text.Encoding]::UTF8.GetBytes($request)) -ContentType 'application/json; charset=utf-8'
Invoke-RestMethod "$baseUrl/shutdown" -Method Post -Headers $headers
```

`POST /v1/chat/completions`에 `stream: true`를 주면 SSE로 응답합니다. `max_tokens`와 `max_completion_tokens` 중 하나를 사용합니다. `system`, `user`, `assistant` 메시지와 사용량 포함 스트리밍을 지원합니다. `GET /health`도 같은 Bearer 키를 사용합니다. `POST /shutdown`은 워커를 종료하고 서버를 닫습니다.

## Docker Desktop의 OpenWebUI에서 연결

OpenWebUI 관리자 설정의 **Connections → OpenAI**에서 API 주소로 `http://host.docker.internal:8040/v1`을 입력합니다. `8040`은 서버에서 사용한 포트로 바꿉니다. API 키에는 실행기의 **API 키 복사**로 가져온 값을 입력합니다. 실행기에서 서버를 다시 시작하면 새로 발급한 키로 연결 설정을 갱신합니다. [OpenWebUI 연결 문서](https://docs.openwebui.com/getting-started/quick-start/connect-a-provider/starting-with-openai-compatible/)

OpenWebUI 0.13.5에서는 **관리자 패널 → 설정 → 모델 → 편집 → 기능**에서 이 서버에 연결된 모델의 **내장(빌트인) 도구**를 끄고 저장합니다. OpenWebUI는 이 기능이 켜져 있으면 일반 채팅에도 `tools` 필드를 추가하며, light-llm-serve는 이 필드를 거부합니다. [OpenWebUI 모델별 도구 설정](https://docs.openwebui.com/features/extensibility/plugin/tools/#disabling-builtin-tools-per-model)

## 모델과 하드웨어

- 등록된 모델은 첫 요청에서 SHA-256과 GGUF 메타데이터를 확인한 뒤 로드합니다. `max_loaded`가 2 이상이면 다른 모델의 요청을 동시에 처리할 수 있습니다. 같은 모델에 활성 요청은 한 개입니다. 새 모델이 예산을 넘기면 가장 오래 유휴 상태인 모델부터 종료합니다. 모델이나 메모리 예산이 사용 중이면 서버 전체에서 최대 네 요청이 최대 45초 동안 빈자리를 기다립니다. 대기 자리가 없거나 제한 시간이 지나면 HTTP 429를 반환합니다.
- `memory_budget_mib`는 등록된 GGUF 파일 크기와 모델별 `overhead_mib`의 합으로 계산하는 로드 예산입니다. 시작이나 설정 검증 시 `model footprint exceeds memory budget` 오류가 뜨면, 사용 가능한 메모리에 여유가 있는 경우 화면의 **예산 MiB** 또는 `serve.json`의 `memory_budget_mib`를 메시지에 표시된 최솟값 이상으로 설정합니다. 메모리가 부족하면 더 작은 GGUF를 선택합니다. 운영체제가 강제하는 RAM·VRAM 한도는 별도로 설정해야 합니다. `context`를 늘리거나 VLM을 등록할 때 런타임 메모리를 측정해 여유분을 조정합니다.
- `kv_cache`는 기본 `f16` 또는 저비트 `q8_0`, `q4_0`을 선택합니다. 저비트 KV 캐시 지원 여부는 모델과 백엔드에 따라 달라집니다. **KV 캐시를 RAM에 유지**(`kv_cache_on_cpu`)를 선택하면 GPU 오프로딩 시에도 KV 캐시를 시스템 RAM에 둡니다. [llama.cpp 서버 옵션](https://github.com/ggml-org/llama.cpp/blob/b12887/tools/server/README.md)
- `template`의 기본값 `auto`는 검증된 GGUF의 메타데이터에서 llama.cpp 내장 템플릿을 선택합니다. `DeepSeek-R1-Distill-Qwen-7B-Uncensored.Q4_K_M.gguf`는 `deepseek3`로 매핑됩니다. 자동 판별이 실패하거나 기존 모델에 템플릿을 직접 지정한 경우 **편집 → 채팅 템플릿**에서 값을 지정할 수 있습니다. 단일 파일 GGUF v3 모델을 지원합니다. VLM은 맞는 GGUF 프로젝터를 선택하면 `image_url.url`로 최대 1536 × 1536 크기의 8-bit RGB/RGBA PNG 데이터 URL 한 장을 받을 수 있습니다.

| 실행 장치 | `device` | 동작 |
| --- | --- | --- |
| CPU | `cpu` | 기본값입니다. CPU와 시스템 RAM을 사용합니다. |
| CPU + GPU 자동 | `auto` | `vram_reserve_mib`(기본 1024 MiB)를 GPU마다 남기도록 배치합니다. 워커 초기화가 실패하면 CPU로 다시 시도합니다. |
| CPU + GPU 수동 | `hybrid` | `gpu_layers`(1~512)로 GPU에 올릴 레이어 수를 지정합니다. 남은 레이어는 CPU에서 실행합니다. |
| GPU 최대 사용 | `gpu` | GPU 대응 런타임에 모든 레이어의 오프로딩을 요청합니다. |

### 응답 생성

모델마다 `generation`에 기본값을 저장할 수 있습니다. 클라이언트가 명시한 값이 기본값에 우선하며, 요청한 토큰 수는 모델의 요청 상한 이하이고 `context`보다 작아야 합니다.

| 설정 | 기본값 | 범위 |
| --- | --- | --- |
| `max_tokens` | 128 | 1 이상이며 요청 상한 이하 |
| `max_tokens_limit` | 2048 | 1~8192 |
| `temperature` | 0.1 | 0~2 |
| `top_p` | llama.cpp 기본값 | 0~1 |

## 신뢰 경계와 검증

API와 워커는 IPv4 루프백에 바인딩합니다. 공개 API는 Bearer 키를 요구하고 브라우저 Origin 헤더를 거부합니다. 워커는 별도의 키를 사용하며, 모델 다운로드, 원격 미디어, 웹 UI, 프롬프트 캐시를 기본 경로에서 차단합니다. 다운로드 목록의 모델은 고정된 배포본의 크기와 SHA-256으로 검증합니다. 직접 선택한 파일은 등록 당시의 내용으로 고정하며, 이미 제공된 배포자 체크섬이 있으면 자동으로 확인합니다.

이 버전은 본인만 제어하는 PC와 파일을 전제로 합니다. 네이티브 워커는 현재 사용자 권한의 별도 프로세스이며 OS 샌드박스와 강제 메모리 한도는 미구현입니다. 다른 로컬 사용자가 워커 포트나 파일을 바꿀 수 있는 환경에는 격리가 필요합니다. 신뢰하지 않는 모델이나 이미지를 처리하기 전에는 OS 격리와 네이티브 의존성 감사를 완료해야 합니다. 강제 종료 시 프로세스 트리 정리는 OS 감독자에 의존합니다.

```powershell
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
```

[Rust 의존성 SBOM](sbom.cdx.json)은 `Cargo.lock`의 패키지와 SHA-256을 기록합니다. 배포 게이트에는 선택한 네이티브 빌드와 GPU 런타임의 SBOM, 공개 권고 검토, 퍼징, 플랫폼별 메모리 및 동시성 검사, 모델 품질 및 자원 벤치마크가 남아 있습니다.
