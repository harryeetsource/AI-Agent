//! Native local image inference through stable-diffusion.cpp's asynchronous API.
use crate::ToolSpec;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::blocking::{Client, Response};
use runtime::PermissionMode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub const TOOL_NAME: &str = "GenerateImage";
pub const EDIT_TOOL: &str = "EditImage";
pub const INSPECT_TOOL: &str = "InspectImage";
pub const MAX_UPLOAD_BYTES: usize = 12 * 1024 * 1024;
const MAX_REFERENCES: usize = 3;
pub fn is_image_output_tool(name: &str) -> bool {
    name.eq_ignore_ascii_case(TOOL_NAME) || name.eq_ignore_ascii_case(EDIT_TOOL)
}
pub fn is_image_tool(name: &str) -> bool {
    is_image_output_tool(name) || name.eq_ignore_ascii_case(INSPECT_TOOL)
}
pub fn vision_enabled() -> bool {
    enabled() && env::var("CLAW_VISION_ENABLED").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}
const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_JSON_BYTES: u64 = 48 * 1024 * 1024;
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
static GENERATION_LOCK: Mutex<()> = Mutex::new(());

pub fn enabled() -> bool {
    env::var("CLAW_IMAGE_ENABLED").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: TOOL_NAME,
        description: "Generate one image from a text description using the configured local diffusion server. Returns the generated image ID and local PNG path.",
        required_permission: PermissionMode::WorkspaceWrite,
        input_schema: json!({
            "type":"object",
            "properties":{
                "prompt":{"type":"string","minLength":1,"maxLength":4000},
                "negative_prompt":{"type":"string","maxLength":2000},
                "width":{"type":"integer","minimum":256,"maximum":1536,"multipleOf":32},
                "height":{"type":"integer","minimum":256,"maximum":1536,"multipleOf":32},
                "steps":{"type":"integer","minimum":1,"maximum":60},
                "seed":{"type":"integer","minimum":0,"maximum":4294967295u64}
            },
            "required":["prompt"],"additionalProperties":false
        }),
    }
}

pub fn edit_spec() -> ToolSpec {
    let mut tool = spec();
    tool.name = EDIT_TOOL;
    tool.description = "Edit one or more existing local images with a text instruction. Use the exact uploaded or generated image IDs from the conversation.";
    tool.input_schema["properties"]["reference_ids"] = json!({
        "type":"array","items":{"type":"string","minLength":36,"maxLength":36},
        "minItems":1,"maxItems":3
    });
    tool.input_schema["required"] = json!(["prompt","reference_ids"]);
    tool
}

pub fn inspect_spec() -> ToolSpec {
    ToolSpec {
        name: INSPECT_TOOL,
        description: "Inspect uploaded or generated images using the local vision-language model. Returns a textual observation, not a new image.",
        required_permission: PermissionMode::WorkspaceWrite,
        input_schema: json!({
            "type":"object",
            "properties":{
                "prompt":{"type":"string","minLength":1,"maxLength":4000},
                "reference_ids":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":3}
            },
            "required":["prompt","reference_ids"],"additionalProperties":false
        }),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    prompt: String,
    #[serde(default)]
    negative_prompt: String,
    #[serde(default = "default_size")]
    width: u32,
    #[serde(default = "default_size")]
    height: u32,
    #[serde(default = "default_steps")]
    steps: u32,
    seed: Option<u32>,
    #[serde(default)]
    reference_ids: Vec<String>,
}
fn default_size() -> u32 { 1024 }
fn default_steps() -> u32 { 30 }

impl Input {
    fn validate(&self) -> Result<(), String> {
        if self.prompt.trim().is_empty() || self.prompt.chars().count() > 4000
            || self.negative_prompt.chars().count() > 2000
            || self.prompt.contains('\0') || self.negative_prompt.contains('\0')
        {
            return Err("invalid image prompt".into());
        }
        if ![self.width, self.height].iter().all(|n| (256..=1536).contains(n) && n % 32 == 0)
            || u64::from(self.width) * u64::from(self.height) > 1_572_864
        {
            return Err("dimensions must be multiples of 32 between 256 and 1536, at most 1,572,864 pixels".into());
        }
        if !(1..=60).contains(&self.steps) {
            return Err("steps must be between 1 and 60".into());
        }
        Ok(())
    }

    fn request(&self, seed: u32) -> Value {
        // The server owns model selection, scheduler, CFG, and sampler configuration.
        // A prompt cannot alter request structure or supply arbitrary API fields.
        json!({
            "prompt": self.prompt,
            "negative_prompt": self.negative_prompt,
            "width": self.width,
            "height": self.height,
            "seed": seed,
            "batch_count": 1,
            "sample_params": {"sample_steps": self.steps},
            "preview": "none",
            "output_format": "png",
            "embed_image_metadata": false
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ImageResult {
    pub image_id: String,
    pub path: String,
    pub seed: u32,
    pub width: u32,
    pub height: u32,
    pub steps: u32,
    pub backend_job_id: String,
    #[serde(default)]
    pub reference_ids: Vec<String>,
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 36 && Uuid::parse_str(id).is_ok()
        && id.bytes().enumerate().all(|(i,b)| {
            if matches!(i,8|13|18|23) { b == b'-' } else { b.is_ascii_hexdigit() }
        })
}

fn valid_job_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'_'|b'-'))
}

pub fn output_dir() -> PathBuf {
    env::var_os("CLAW_IMAGE_OUTPUT_DIR")
        .map_or_else(|| PathBuf::from("data/images"), PathBuf::from)
}

pub fn read_generated_png(id: &str) -> Result<Vec<u8>, String> {
    if !enabled() || !valid_id(id) { return Err("image not found".into()); }
    let path = output_dir().join(format!("{id}.png"));
    let meta = fs::symlink_metadata(&path).map_err(string_error)?;
    if !meta.is_file() || meta.len() > MAX_IMAGE_BYTES { return Err("invalid image file".into()); }
    let mut bytes = Vec::new();
    fs::File::open(path).map_err(string_error)?.take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes).map_err(string_error)?;
    png_dimensions(&bytes)?;
    Ok(bytes)
}

fn png_dimensions(bytes: &[u8]) -> Result<(u32,u32),String> {
    if bytes.len() < 33 || bytes.len() as u64 > MAX_IMAGE_BYTES || !bytes.starts_with(PNG_MAGIC)
        || &bytes[8..16] != b"\0\0\0\rIHDR" {
        return Err("invalid or oversized PNG image".into());
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().map_err(string_error)?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().map_err(string_error)?);
    if width == 0 || height == 0 || u64::from(width)*u64::from(height) > 1_572_864 {
        return Err("invalid PNG dimensions".into());
    }
    Ok((width,height))
}

fn string_error(e: impl std::fmt::Display) -> String { e.to_string() }

fn local_base(raw: &str) -> Result<String, String> {
    let url = reqwest::Url::parse(raw).map_err(string_error)?;
    if url.scheme() != "http"
        || !matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
        || !url.username().is_empty() || url.password().is_some()
        || url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return Err("CLAW_SD_URL must be a numeric loopback HTTP origin, e.g. http://127.0.0.1:8188".into());
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

fn response_json(response: Response) -> Result<Value, String> {
    let status = response.status();
    if !status.is_success() {
        // Do not include arbitrary backend response HTML or huge error strings.
        return Err(format!("stable-diffusion.cpp returned HTTP {status}"));
    }
    let mut bytes = Vec::new();
    response.take(MAX_JSON_BYTES + 1).read_to_end(&mut bytes).map_err(string_error)?;
    if bytes.len() as u64 > MAX_JSON_BYTES { return Err("diffusion JSON response too large".into()); }
    serde_json::from_slice(&bytes).map_err(string_error)
}

fn decode_result(job: &Value, input: &Input) -> Result<Vec<u8>,String> {
    if job.pointer("/result/output_format").and_then(Value::as_str) != Some("png") {
        return Err("diffusion server returned a non-PNG output".into());
    }
    let images = job.pointer("/result/images").and_then(Value::as_array)
        .ok_or("diffusion result missing images")?;
    if images.len() != 1 { return Err("expected exactly one output image".into()); }
    let encoded = images[0].get("b64_json").and_then(Value::as_str).ok_or("missing image bytes")?;
    if encoded.len() as u64 > MAX_IMAGE_BYTES.div_ceil(3) * 4 {
        return Err("encoded image exceeds size limit".into());
    }
    let bytes = STANDARD.decode(encoded).map_err(string_error)?;
    if png_dimensions(&bytes)? != (input.width,input.height) {
        return Err("generated PNG dimensions differ from the request".into());
    }
    Ok(bytes)
}

// Build local artifact ID independently from the backend's opaque job ID.
fn save_image(dir: &Path, bytes: &[u8], input: &Input, seed: u32, job_id: &str)
    -> Result<ImageResult,String>
{
    fs::create_dir_all(dir).map_err(string_error)?;
    let id = Uuid::new_v4().to_string();
    let path = dir.join(format!("{id}.png"));
    let temp = dir.join(format!("{id}.png.part"));
    let metadata_path = dir.join(format!("{id}.json"));
    let metadata_temp = dir.join(format!("{id}.json.part"));
    let result = ImageResult {
        image_id:id, path:path.to_string_lossy().into_owned(), seed,
        width:input.width, height:input.height, steps:input.steps,
        backend_job_id:job_id.to_string(),
        reference_ids:input.reference_ids.clone(),
    };
    let metadata = serde_json::to_vec_pretty(&result).map_err(string_error)?;
    let publish = (|| -> std::io::Result<()> {
        let mut image_file = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        image_file.write_all(bytes)?;
        image_file.sync_all()?;
        drop(image_file);
        let mut meta_file = fs::OpenOptions::new().write(true).create_new(true).open(&metadata_temp)?;
        meta_file.write_all(&metadata)?;
        meta_file.sync_all()?;
        drop(meta_file);
        fs::rename(&metadata_temp,&metadata_path)?;
        fs::rename(&temp,&path)?;
        Ok(())
    })();
    if let Err(error) = publish {
        let _ = fs::remove_file(&temp);
        let _ = fs::remove_file(&metadata_temp);
        let _ = fs::remove_file(&metadata_path);
        return Err(string_error(error));
    }
    Ok(result)
}

fn request_cancel(client: &Client, base: &str, id: &str) -> bool {
    client.post(format!("{base}/sdcpp/v1/jobs/{id}/cancel"))
        .timeout(Duration::from_secs(5)).send().is_ok_and(|r| r.status().is_success())
}

fn generate(client: &Client, base: &str, input: &Input, seed: u32, timeout: Duration, references: &[String])
    -> Result<(String,Vec<u8>), String>
{
    let mut body = input.request(seed);
    if !references.is_empty() { body["ref_images"] = json!(references); }
    let submitted = client.post(format!("{base}/sdcpp/v1/img_gen"))
        .json(&body).send().map_err(string_error)?;
    if submitted.status().as_u16() != 202 {
        return Err(format!("diffusion job submission expected 202, received {}", submitted.status()));
    }
    let queued = response_json(submitted)?;
    let id = queued.get("id").and_then(Value::as_str).filter(|id| valid_job_id(id))
        .ok_or("diffusion server returned an invalid job ID")?.to_string();
    // Construct the endpoint from our trusted loopback origin rather than following a supplied URL.
    let poll = format!("{base}/sdcpp/v1/jobs/{id}");
    let deadline = Instant::now() + timeout;
    loop {
        if Instant::now() >= deadline {
            let requested = request_cancel(client,base,&id);
            return Err(format!("image job {id} timed out; cancellation requested: {requested} (check server for final status)"));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        let job = match client.get(&poll).timeout(remaining.min(Duration::from_secs(30))).send()
            .map_err(string_error).and_then(response_json) {
            Ok(job) => job,
            Err(error) => {
                let requested = request_cancel(client,base,&id);
                return Err(format!("cannot poll image job {id}: {error}; cancellation requested: {requested}"));
            }
        };
        if job.get("id").and_then(Value::as_str) != Some(id.as_str()) {
            let _ = request_cancel(client,base,&id);
            return Err("diffusion server returned a mismatched job ID".into());
        }
        match job.get("status").and_then(Value::as_str) {
            Some("completed") => return decode_result(&job,input).map(|bytes| (id,bytes)),
            Some("failed" | "cancelled") => {
                let error = job.pointer("/error/message").and_then(Value::as_str).unwrap_or("no details");
                return Err(format!("image job {id} unsuccessful: {}", error.chars().take(500).collect::<String>()));
            }
            // Accept documented states plus nonterminal states from newer versions.
            Some("queued" | "loading" | "generating" | "running" | "encoding") => {},
            _ => {
                let _ = request_cancel(client,base,&id);
                return Err("unknown diffusion job status".into());
            }
        }
        thread::sleep(Duration::from_millis(500).min(deadline.saturating_duration_since(Instant::now())));
    }
}

pub fn execute(value: &Value) -> Result<String, String> {
    execute_image(value, false)
}
pub fn execute_edit(value: &Value) -> Result<String, String> {
    execute_image(value, true)
}
fn execute_image(value: &Value, editing: bool) -> Result<String, String> {
    if !enabled() { return Err("image generation disabled; set CLAW_IMAGE_ENABLED=1".into()); }
    let input: Input = serde_json::from_value(value.clone()).map_err(string_error)?;
    input.validate()?;
    if editing != !input.reference_ids.is_empty() {
        return Err("EditImage requires reference_ids; GenerateImage does not accept them".into());
    }
    let references = if editing { load_references(&input.reference_ids)? } else { Vec::new() };
    let base = local_base(&env::var("CLAW_SD_URL").unwrap_or_else(|_| "http://127.0.0.1:8188".into()))?;
    let timeout = env::var("CLAW_IMAGE_TIMEOUT_SECONDS").unwrap_or_else(|_| "900".into())
        .parse::<u64>().map_err(string_error)?;
    if !(10..=3600).contains(&timeout) { return Err("image timeout must be 10–3600 seconds".into()); }
    let seed = input.seed.unwrap_or_else(|| SystemTime::now().duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u32));
    let _guard = GENERATION_LOCK.try_lock()
        .map_err(|_| "another image generation is active in this process")?;
    let client = Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5)).timeout(Duration::from_secs(30))
        .build().map_err(string_error)?;
    let (id, bytes) = generate(&client,&base,&input,seed,Duration::from_secs(timeout),&references)?;
    let result = save_image(&output_dir(),&bytes,&input,seed,&id)?;
    serde_json::to_string(&result).map_err(string_error)
}

#[derive(Debug, Serialize)]
pub struct UploadedImage {
    pub image_id: String,
    pub width: u32,
    pub height: u32,
}

pub fn upload_png(bytes: &[u8]) -> Result<UploadedImage, String> {
    if !enabled() { return Err("image features disabled".into()); }
    if bytes.len() > MAX_UPLOAD_BYTES { return Err("upload exceeds 12 MiB".into()); }
    let (width,height) = png_dimensions(bytes)?;
    if width > 1536 || height > 1536 { return Err("upload dimensions exceed 1536".into()); }
    // Fully decode bounded PNG data before exposing it as a local artifact.
    image::load_from_memory_with_format(bytes, image::ImageFormat::Png).map_err(string_error)?;
    let dir = output_dir();
    fs::create_dir_all(&dir).map_err(string_error)?;
    let id = Uuid::new_v4().to_string();
    let path = dir.join(format!("{id}.png"));
    let pending = dir.join(format!("{id}.png.part"));
    let result = (|| -> std::io::Result<()> {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&pending)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&pending, &path)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&pending);
        return Err(string_error(error));
    }
    Ok(UploadedImage { image_id:id, width, height })
}

/// List the newest local image artifacts, including uploads. IDs only, no filesystem paths.
pub fn list_images() -> Result<Vec<String>, String> {
    if !enabled() { return Err("image features disabled".into()); }
    let entries = match fs::read_dir(output_dir()) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(string_error(e)),
    };
    let mut images = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|x| x.to_str()) != Some("png") { continue; }
        let Some(id) = path.file_stem().and_then(|x| x.to_str()).filter(|id| valid_id(id)) else { continue; };
        let Ok(meta) = fs::symlink_metadata(&path) else { continue; };
        if !meta.is_file() || meta.len() > MAX_IMAGE_BYTES { continue; }
        images.push((meta.modified().unwrap_or(UNIX_EPOCH), id.to_string()));
    }
    images.sort_unstable_by(|a,b| b.cmp(a));
    Ok(images.into_iter().take(100).map(|(_,id)| id).collect())
}

fn load_references(ids: &[String]) -> Result<Vec<String>, String> {
    if ids.is_empty() || ids.len() > MAX_REFERENCES {
        return Err("provide one to three local image IDs".into());
    }
    let mut total = 0usize;
    let mut references = Vec::with_capacity(ids.len());
    for id in ids {
        let bytes = read_generated_png(id)?;
        total = total.checked_add(bytes.len()).ok_or("reference size overflow")?;
        if total > MAX_IMAGE_BYTES as usize {
            return Err("combined references exceed 32 MiB".into());
        }
        references.push(format!("data:image/png;base64,{}", STANDARD.encode(bytes)));
    }
    Ok(references)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InspectInput {
    prompt: String,
    reference_ids: Vec<String>,
}

pub fn execute_inspect(value: &Value) -> Result<String, String> {
    if !vision_enabled() { return Err("vision disabled; start llama-server with its matching --mmproj and set CLAW_VISION_ENABLED=1".into()); }
    let input: InspectInput = serde_json::from_value(value.clone()).map_err(string_error)?;
    if input.prompt.trim().is_empty() || input.prompt.chars().count() > 4000 || input.prompt.contains('\0') {
        return Err("invalid inspection prompt".into());
    }
    let references = load_references(&input.reference_ids)?;
    let base = local_base(&env::var("CLAW_RUNNER_BASE_URL").unwrap_or_else(|_| "http://127.0.0.1:8081".into()))?;
    let mut content = vec![json!({"type":"text","text":input.prompt})];
    for url in references {
        content.push(json!({"type":"image_url","image_url":{"url":url}}));
    }
    let client = Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5)).timeout(Duration::from_secs(180))
        .build().map_err(string_error)?;
    let value = response_json(client.post(format!("{base}/v1/chat/completions")).json(&json!({
        "model":"local","messages":[{"role":"user","content":content}],
        "max_tokens":1024,"stream":false
    })).send().map_err(string_error)?)?;
    let text = value.pointer("/choices/0/message/content").and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty()).ok_or("vision model returned no text")?;
    Ok(text.chars().take(16000).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_requests_and_bounds() {
        let input: Input = serde_json::from_value(json!({"prompt":"\"}], injected","seed":17})).unwrap();
        input.validate().unwrap();
        let body = input.request(17);
        assert_eq!(body["prompt"],input.prompt);
        assert_eq!(body["seed"],17);
        assert_eq!(body["sample_params"]["sample_steps"],30);
        assert_eq!(body["batch_count"],1);
        let invalid: Input = serde_json::from_value(json!({"prompt":"test","width":100})).unwrap();
        assert!(invalid.validate().is_err());
        assert!(serde_json::from_value::<Input>(json!({"prompt":"test","url":"https://example.org"})).is_err());
    }

    #[test]
    fn loopback_and_identifiers() {
        assert!(local_base("http://127.0.0.1:8188").is_ok());
        assert!(local_base("http://[::1]:8188").is_ok());
        assert!(local_base("http://example.org").is_err());
        assert!(local_base("http://127.0.0.1:8188/path").is_err());
        assert!(valid_id("12345678-1234-abcd-1234-123456789abc"));
        assert!(!valid_id("../secret"));
        assert!(valid_job_id("job_01HTXYZABC"));
        assert!(!valid_job_id("../secret"));
        assert!(png_dimensions(b"not PNG").is_err());
    }

    #[test]
    fn rejects_malformed_result() {
        let input: Input = serde_json::from_value(json!({"prompt":"test"})).unwrap();
        assert!(decode_result(&json!({"result":{"output_format":"png","images":[{"b64_json":"invalid!"}]}}),&input).is_err());
        assert!(decode_result(&json!({"result":{"output_format":"jpeg","images":[]}}),&input).is_err());
        assert!(decode_result(&json!({"result":{"output_format":"png","images":[]}}),&input).is_err());
    }
}
