//! A real clawd process against a synthetic language runner and native diffusion API.
//! Run: cargo test -p clawd --test image_e2e -- --nocapture
use axum::{
    Json, Router, extract::{Path as RoutePath, State}, http::StatusCode,
    response::{IntoResponse, Response}, routing::{get,post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value,json};
use std::{
    fs, net::TcpListener as StdListener,
    process::{Child, Command, Stdio},
    sync::{Arc, atomic::{AtomicUsize,Ordering}},
    time::Duration,
};
use tokio::{net::TcpListener, time::sleep};

const FIXTURE: &[u8] = include_bytes!("fixtures/test.png");
const PROMPT: &str = "A lighthouse at sunset, with \"quoted\" detail.";
const JOB: &str = "job_NATIVE_TEST_123";

#[derive(Default)]
struct MockState {
    submissions: AtomicUsize,
    polls: AtomicUsize,
    mode: AtomicUsize, // 0 success, 1 queue full, 2 failure, 3 bad payload, 4 never finishes
    cancels: AtomicUsize,
    edits: AtomicUsize,
    inspections: AtomicUsize,
}

async fn runner(Json(body): Json<Value>) -> Response {
    let advertised = body.get("tools").and_then(Value::as_array).is_some_and(|tools|
        tools.iter().any(|tool| tool["name"] == "GenerateImage"));
    if !advertised {
        return (StatusCode::BAD_REQUEST,Json(json!({"error":"GenerateImage not advertised"}))).into_response();
    }
    let text = body["messages"].as_array().and_then(|m| m.last())
        .and_then(|v| v.pointer("/content/0/text")).and_then(Value::as_str).unwrap_or("");
    let width = if text.contains("invalid") { 100 } else { 256 };
    let mut input = json!({"prompt":PROMPT,"negative_prompt":"blur","width":width,"height":256,"steps":12,"seed":123});
    let name = if let Some(id) = text.strip_prefix("Edit image ") {
        if !body["tools"].as_array().is_some_and(|tools| tools.iter().any(|tool| tool["name"] == "EditImage")) {
            return StatusCode::BAD_REQUEST.into_response();
        }
        input["reference_ids"] = json!([id]);
        "EditImage"
    } else { "GenerateImage" };
    Json(json!({
        "id":"mock-message","type":"message","role":"assistant","model":"mock",
        "stop_reason":"tool_use",
        "content":[{"type":"tool_use","id":"call-1","name":name,"input":input}],
        "usage":{"input_tokens":50,"output_tokens":10}
    })).into_response()
}

async fn submit(State(state): State<Arc<MockState>>, Json(mut body): Json<Value>) -> Response {
    let expected = json!({
        "prompt":PROMPT,"negative_prompt":"blur","width":256,"height":256,"seed":123,
        "batch_count":1,"sample_params":{"sample_steps":12},"preview":"none",
        "output_format":"png","embed_image_metadata":false
    });
    if let Some(refs) = body.as_object_mut().and_then(|map| map.remove("ref_images")) {
        assert_eq!(refs, json!([format!("data:image/png;base64,{}", STANDARD.encode(FIXTURE))]));
        state.edits.fetch_add(1,Ordering::SeqCst);
    }
    if body != expected {
        return (StatusCode::BAD_REQUEST,Json(json!({"expected":expected,"actual":body}))).into_response();
    }
    if state.mode.load(Ordering::SeqCst) == 1 {
        return (StatusCode::TOO_MANY_REQUESTS,Json(json!({"error":"queue full"}))).into_response();
    }
    state.submissions.fetch_add(1,Ordering::SeqCst);
    state.polls.store(0,Ordering::SeqCst);
    (StatusCode::ACCEPTED,Json(json!({"id":JOB,"kind":"img_gen","status":"queued",
        "poll_url":"https://example.invalid/never-follow"}))).into_response()
}

async fn poll(State(state): State<Arc<MockState>>, RoutePath(id): RoutePath<String>) -> Response {
    if id != JOB { return StatusCode::NOT_FOUND.into_response(); }
    let poll_index = state.polls.fetch_add(1,Ordering::SeqCst);
    let mode = state.mode.load(Ordering::SeqCst);
    if poll_index == 0 || mode == 4 {
        return Json(json!({"id":JOB,"status":"generating","result":null})).into_response();
    }
    if mode == 2 {
        return Json(json!({"id":JOB,"status":"failed","error":{"message":"mock backend failure"}})).into_response();
    }
    let encoded = if mode == 3 { "not base64!".to_string() } else { STANDARD.encode(FIXTURE) };
    Json(json!({"id":JOB,"status":"completed","result":{"output_format":"png","images":[
        {"index":0,"b64_json":encoded}
    ]}})).into_response()
}

async fn cancel(State(state): State<Arc<MockState>>, RoutePath(id): RoutePath<String>) -> Response {
    if id != JOB { return StatusCode::NOT_FOUND.into_response(); }
    state.cancels.fetch_add(1,Ordering::SeqCst);
    Json(json!({"id":JOB,"status":"cancelled","cancel_requested":true})).into_response()
}

async fn inspect(State(state): State<Arc<MockState>>, Json(body): Json<Value>) -> Response {
    assert_eq!(body["model"], "local");
    assert_eq!(body["messages"][0]["content"][0]["text"],"Describe the image");
    assert_eq!(body["messages"][0]["content"][1]["image_url"]["url"],
        format!("data:image/png;base64,{}", STANDARD.encode(FIXTURE)));
    state.inspections.fetch_add(1,Ordering::SeqCst);
    Json(json!({"choices":[{"message":{"content":"A synthetic test picture."}}]})).into_response()
}

struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn conversation(client: &reqwest::Client, origin: &str, text: &str) -> String {
    let response = client.post(format!("{origin}/v1/messages"))
        .json(&json!({"model":"local","max_tokens":512,"messages":[{"role":"user","content":[
            {"type":"text","text":text}
        ]}]})).send().await.expect("daemon HTTP request");
    let status = response.status();
    let value: Value = response.json().await.expect("daemon response JSON");
    assert!(status.is_success(), "{status}: {value}");
    value.pointer("/content/0/text").and_then(Value::as_str).expect("assistant text").to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn native_image_end_to_end() {
    let state = Arc::new(MockState::default());
    let mock = Router::new()
        .route("/v1/messages",post(runner))
        .route("/v1/chat/completions",post(inspect))
        .route("/sdcpp/v1/img_gen",post(submit))
        .route("/sdcpp/v1/jobs/{id}",get(poll))
        .route("/sdcpp/v1/jobs/{id}/cancel",post(cancel))
        .with_state(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_origin = format!("http://{}",listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener,mock).await.unwrap(); });

    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("images");
    let config = temp.path().join("config");
    fs::create_dir_all(&config).unwrap();
    let free = StdListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let origin = format!("http://127.0.0.1:{port}");
    let mut process = OwnedChild(Command::new(env!("CARGO_BIN_EXE_clawd"))
        .current_dir(temp.path())
        .env("HOME",temp.path()).env("USERPROFILE",temp.path())
        .env("CLAUDE_CONFIG_HOME",&config)
        .env("CLAWD_HOST","127.0.0.1").env("CLAWD_PORT",port.to_string())
        .env("CLAW_RUNNER_BASE_URL",&mock_origin).env("CLAW_RUNNER_MESSAGES_PATH","/v1/messages")
        .env("CLAW_IMAGE_ENABLED","1").env("CLAW_VISION_ENABLED","1").env("CLAW_IMAGES_ONLY","0").env("CLAW_SD_URL",&mock_origin)
        .env("CLAW_IMAGE_TIMEOUT_SECONDS","10").env("CLAW_IMAGE_OUTPUT_DIR",&out)
        .env("CLAWD_DB_PATH",temp.path().join("test.sqlite"))
        .stdout(Stdio::inherit()).stderr(Stdio::inherit()).spawn().unwrap());
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(25)).build().unwrap();
    let mut ready = false;
    for _ in 0..100 {
        assert!(process.0.try_wait().unwrap().is_none(),"daemon exited before ready");
        if let Ok(r) = client.get(format!("{origin}/health")).send().await {
            if r.status().is_success() {
                let health: Value = r.json().await.unwrap();
                assert_eq!(health["image_generation_enabled"],true);
                ready = true;
                break;
            }
        }
        sleep(Duration::from_millis(100)).await;
    }
    assert!(ready,"daemon readiness timeout");
    let text = conversation(&client,&origin,"Generate a lighthouse image").await;
    let id = text.split("![Generated image](/images/").nth(1)
        .and_then(|s| s.split(')').next()).expect("image marker");
    assert!(tools::image_generation::valid_id(id),"{text}");
    let http_image = client.get(format!("{origin}/images/{id}")).send().await.unwrap();
    assert_eq!(http_image.status(),StatusCode::OK);
    assert_eq!(http_image.bytes().await.unwrap().as_ref(),FIXTURE);
    assert_eq!(fs::read(out.join(format!("{id}.png"))).unwrap(),FIXTURE);
    let metadata: Value = serde_json::from_slice(&fs::read(out.join(format!("{id}.json"))).unwrap()).unwrap();
    assert_eq!(metadata["seed"],123);
    assert_eq!(metadata["width"],256);
    assert_eq!(metadata["height"],256);
    assert_eq!(metadata["steps"],12);
    assert_eq!(metadata["backend_job_id"],JOB);
    assert_eq!(state.submissions.load(Ordering::SeqCst),1);
    assert!(state.polls.load(Ordering::SeqCst)>=2);
    println!("PASS: daemon -> LLM tool call -> native job -> PNG and metadata -> HTTP image");

    let text = conversation(&client,&origin,"Generate invalid dimensions").await;
    assert!(text.contains("Image generation failed"),"{text}");
    assert_eq!(state.submissions.load(Ordering::SeqCst),1);
    state.mode.store(1,Ordering::SeqCst);
    let text = conversation(&client,&origin,"Generate another image").await;
    assert!(text.contains("429"),"{text}");
    state.mode.store(2,Ordering::SeqCst);
    let text = conversation(&client,&origin,"Generate another image").await;
    assert!(text.contains("mock backend failure"),"{text}");
    state.mode.store(3,Ordering::SeqCst);
    let text = conversation(&client,&origin,"Generate another image").await;
    assert!(text.contains("Image generation failed"),"{text}");
    state.mode.store(4,Ordering::SeqCst);
    let text = conversation(&client,&origin,"Generate another image").await;
    assert!(text.contains("timed out") && text.contains("cancellation requested: true"),"{text}");
    assert_eq!(state.cancels.load(Ordering::SeqCst),1);
    assert_eq!(fs::read_dir(&out).unwrap().count(),2,"failed jobs must not publish output");
    let missing = client.get(format!("{origin}/images/not-an-id")).send().await.unwrap();
    assert_eq!(missing.status(),StatusCode::NOT_FOUND);
    println!("PASS: invalid input, queue full, backend error, malformed result, timeout/cancel and invalid ID");
    state.mode.store(0,Ordering::SeqCst);
    let upload = client.post(format!("{origin}/images/upload")).header("Content-Type","image/png")
        .body(FIXTURE.to_vec()).send().await.unwrap();
    assert_eq!(upload.status(),StatusCode::CREATED);
    let uploaded: Value = upload.json().await.unwrap();
    let uploaded_id = uploaded["image_id"].as_str().unwrap();
    assert!(tools::image_generation::valid_id(uploaded_id));
    assert_eq!(client.get(format!("{origin}/images/{uploaded_id}")).send().await.unwrap().bytes().await.unwrap().as_ref(), FIXTURE);
    let malformed = client.post(format!("{origin}/images/upload")).header("Content-Type","image/png")
        .body("not PNG").send().await.unwrap();
    assert_eq!(malformed.status(),StatusCode::BAD_REQUEST);
    let edit = client.post(format!("{origin}/image-actions/edit")).json(&json!({
        "prompt":PROMPT,"negative_prompt":"blur","width":256,"height":256,"steps":12,"seed":123,
        "reference_ids":[uploaded_id]
    })).send().await.unwrap();
    assert_eq!(edit.status(),StatusCode::OK);
    let edited: Value = edit.json().await.unwrap();
    let edited_id = edited["image_id"].as_str().unwrap();
    assert_ne!(edited_id, uploaded_id);
    assert_eq!(edited["reference_ids"],json!([uploaded_id]));
    assert_eq!(state.edits.load(Ordering::SeqCst),1);
    let direct = client.post(format!("{origin}/image-actions/generate")).json(&json!({
        "prompt":PROMPT,"negative_prompt":"blur","width":256,"height":256,"steps":12,"seed":123
    })).send().await.unwrap();
    assert_eq!(direct.status(),StatusCode::OK);
    let text = conversation(&client,&origin,&format!("Edit image {edited_id}")).await;
    assert!(text.contains("Edited image"),"{text}");
    assert_eq!(state.edits.load(Ordering::SeqCst),2);
    let inspect_result = client.post(format!("{origin}/image-actions/inspect")).json(&json!({
        "prompt":"Describe the image","reference_ids":[uploaded_id]
    })).send().await.unwrap();
    assert_eq!(inspect_result.status(),StatusCode::OK);
    let observed: Value = inspect_result.json().await.unwrap();
    assert_eq!(observed["text"],"A synthetic test picture.");
    assert_eq!(state.inspections.load(Ordering::SeqCst),1);
    let library: Value = client.get(format!("{origin}/image-library")).send().await.unwrap().json().await.unwrap();
    assert!(library["images"].as_array().unwrap().contains(&json!(uploaded_id)));
    assert!(library["images"].as_array().unwrap().contains(&json!(edited_id)));
    let invalid = client.post(format!("{origin}/image-actions/edit")).json(&json!({
        "prompt":"edit","reference_ids":["../secret"]
    })).send().await.unwrap();
    assert_eq!(invalid.status(),StatusCode::BAD_REQUEST);
    println!("PASS: upload -> edit -> re-edit through agent, direct generate, inspect and persistent library");
    server.abort();
}
