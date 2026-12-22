# Claw — local image generation, editing and vision

This source repository uses the Rust daemon and two native C/C++ inference
runners. No Python, PyTorch, or ComfyUI is needed for image functionality.
The original coding tools remain in the repository. The optional Python REPL
tool is unrelated and is not needed for this setup.

## 1. Install dependencies and model weights

Windows x64: install stable Rust with the MSVC build tools and PowerShell 7.
Download a current compatible native llama.cpp release (llama-server.exe plus
its libraries) and stable-diffusion.cpp release (sd-server.exe plus libraries).
Select the CUDA build for a compatible NVIDIA GPU or the appropriate Vulkan
or CPU build for your hardware. The API and CLI flags change over time.

Upstream:
- https://github.com/ggml-org/llama.cpp/releases
- https://github.com/leejet/stable-diffusion.cpp/releases
- https://github.com/leejet/stable-diffusion.cpp/blob/master/docs/models/qwen_image_2.1.md
- https://github.com/leejet/stable-diffusion.cpp/blob/master/examples/server/api.md
- https://huggingface.co/leejet/Qwen-Image-2.1-GGUF

Place the weights in the directories already included in this archive:

```text
runners/
  llama/
    llama-server.exe
    [matching DLLs]
  diffusion/
    sd-server.exe
    [matching DLLs]
data/
  models/
    diffusion/
      qwen-image-2.1-step90000-Q6_K.gguf
      Qwen3VL-8B-Instruct-Q4_K_M.gguf
      mmproj-Qwen3VL-8B-Instruct-F16.gguf
      qwen_image_2.1_vae_bf16.safetensors
  images/
```

The first filename is the community checkpoint from the earlier setup. Its
compatibility with this native runner has not been verified; if it fails,
use upstream Qwen Image 2.1 weights and supply the actual path with
-DiffusionModel. Only use weights you have the rights to use.

Remaining component sources:
- https://huggingface.co/Qwen/Qwen3-VL-8B-Instruct-GGUF/resolve/main/Qwen3VL-8B-Instruct-Q4_K_M.gguf
- https://huggingface.co/Qwen/Qwen3-VL-8B-Instruct-GGUF/resolve/main/mmproj-Qwen3VL-8B-Instruct-F16.gguf
- https://huggingface.co/Comfy-Org/Qwen-Image-2.1/resolve/main/vae/qwen_image_2.1_vae_bf16.safetensors

The Qwen3-VL language weights and F16 projector are shared on disk between
the two runners; each has its own runtime allocations. No model.gguf is
necessary. All weights and native executables are external downloads,
not part of the source ZIP.

## 2. Build and launch

From the repository root, in PowerShell 7:

```powershell
cargo build --release -p clawd
.\scripts\Start-ClawNative.ps1
```

Open http://127.0.0.1:8080. The default filenames above are resolved
automatically. To choose different files, use -DiffusionModel, -TextEncoder,
-VisionProjector and -Vae. The default language model is the same path as
the text encoder. A separate -LanguageModel can be supplied; if it is a
different vision model, specify its matching -LanguageVisionProjector.
A text-only alternative disables Inspect mode unless a compatible
LanguageVisionProjector is set.

For generation/editing without a conversational model:

```powershell
.\scripts\Start-ClawNative.ps1 -ImagesOnly
```

This skips llama.cpp entirely. sd-server still needs its own text encoder
and projector. The launcher validates required files and ports, sets
--jinja and --alias local for llama.cpp tool calling, uses --mmproj and
--llm_vision for the respective runners, starts its own processes and waits
for health endpoints. Ctrl+C cleans up owned processes on normal shutdown.
It does not dynamically switch GPU residency. The defaults put llama.cpp
and its projector on CPU and enable diffusion CPU offload. For 16 GB VRAM
begin at 512x512 or 768x768 and batch one, then increase resolution.
Actual peak memory, quality and speed have not been measured.

## 3. Image workflow

- Generate image: set dimensions (multiples of 32), steps and optional seed;
  send a description directly to the diffusion runner.
- Edit image: attach a PNG/JPEG/WebP (browser converts to bounded PNG) or
  select an existing local image; describe the requested change. Up to
  three references can be selected. Dimensions are explicit and can be
  adjusted in the composer. Outputs are saved as new immutable artifacts.
- Inspect image: select reference images and ask a question. This calls
  the configured local vision LLM through /v1/chat/completions.
- Agent chat: selected references are supplied as their exact local IDs.
  The agent may invoke GenerateImage, EditImage, or InspectImage tools.
  Raw pixels are sent only by InspectImage and EditImage when requested.
- Image library: click an uploaded/generated result or a library thumbnail
  to select it as a reference. Click Remove to clear a selected reference.
  Newest 100 artifacts are listed. Original uploads and each generated
  version remain on disk under data/images; generated sidecar JSON records
  seeds, dimensions, and source reference IDs. Conversation history itself
  remains browser-session-only, as in the previous project.

The direct modes do not require structured language-model tool calling.
Generation/editing share the native async /sdcpp/v1/img_gen endpoint;
edits populate ref_images as base64 PNG data URLs, not init_image.
The daemon submits a single job at a time, waits for completion, and attempts
cancellation if its timeout expires. Preview/progress is not streamed to
the browser; there is no manual cancellation, masking brush, or dynamic
GPU model switching in this revision. The configured model must support
reference editing. Check native server logs for unsupported weights.

## 4. Local API

All endpoints assume a trusted local single-user installation bound to loopback.
No remote exposure or multiuser access controls are provided.

| Endpoint | Request | Response |
|---|---|---|
| GET /health | | feature flags |
| POST /images/upload | PNG bytes, Content-Type image/png, max 12 MiB | image_id, width, height |
| POST /image-actions/generate | prompt, optional width/height/steps/seed/negative_prompt | image result |
| POST /image-actions/edit | same + reference_ids array | image result with reference_ids |
| POST /image-actions/inspect | prompt, reference_ids | text |
| GET /image-library | | newest image IDs |
| GET /images/{id} | | local PNG |
| POST /v1/messages | original conversational API | assistant response |

The direct image tools honor the same pre/post tool hooks as chat tools.
IDs must be UUIDs for stored images, not arbitrary filesystem paths.
References are limited to 3 and a combined 32 MiB of image bytes. Uploads
must decode as PNG, max 1536px per axis and 1,572,864 pixels. Generated
dimensions must be 256–1536 multiples of 32 and within the same pixel
budget. Defaults are 1024x1024, 30 steps and a generated seed.

Example editing from PowerShell:

```powershell
$ref = Invoke-RestMethod -Uri "http://127.0.0.1:8080/images/upload" -Method Post -ContentType "image/png" -InFile ".\reference.png"
$body = @{
    prompt = "Change the background to a mountain landscape"
    reference_ids = @($ref.image_id)
    width = 768
    height = 768
    steps = 30
} | ConvertTo-Json
Invoke-RestMethod -Uri "http://127.0.0.1:8080/image-actions/edit" -Method Post -ContentType "application/json" -Body $body
```

Environment:
- CLAW_IMAGE_ENABLED=1
- CLAW_VISION_ENABLED=1 only when llama-server has its projector
- CLAW_IMAGES_ONLY=1 skips conversational requests (launcher skips llama-server)
- CLAW_SD_URL=http://127.0.0.1:8188
- CLAW_RUNNER_BASE_URL=http://127.0.0.1:8081
- CLAW_IMAGE_OUTPUT_DIR=data/images
- CLAW_IMAGE_TIMEOUT_SECONDS=900 (10–3600)

## 5. Test

```powershell
cargo test -p tools image_generation
cargo test -p clawd --test image_e2e -- --nocapture
node tests/test_image_ui.cjs
node tests/test_image_actions.cjs
```

The Rust integration test launches the actual daemon against synthetic native
image and language servers. It exercises generation, upload, editing,
re-editing from chat, vision inspection, history, invalid IDs, malformed PNGs,
failed native jobs and cancellation. The JavaScript tests exercise inline
image rendering and the direct request routing using mocked DOM/network.
No GPU needed for these tests. Actual Cargo compilation and real GPU
inference were blocked in the authoring environment. This is an unverified
source release, not a precompiled or production-tested distribution.
See TEST-RESULTS.md for exact verification status.
