use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Arc;

use serde_json::{json, Value};
use tempfile::TempDir;

use openform_mcp::db::{
    build_form_summary, build_responses_csv, escape_csv_cell, slugify, validate_question,
};
use openform_mcp::mcp::{handle_json_rpc, AppContext, PROTOCOL_VERSION, SUPPORTED_VERSIONS};
use openform_mcp::storage::{
    encode_r2_object_key, parse_d1_response, parse_r2_list_response, LocalUploads, SqliteDatabase,
};
use openform_mcp::types::{Form, FormResponse, QuestionConfig};

fn make_ctx() -> (AppContext, TempDir) {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("openform.sqlite");
    let uploads_path = dir.path().join("uploads");
    let db = Arc::new(SqliteDatabase::open(&db_path).expect("open sqlite"));
    let uploads = Arc::new(LocalUploads::new(uploads_path).expect("local uploads"));
    let ctx = AppContext::new(db, uploads, Some("https://forms.coachmax.training"), None);
    (ctx, dir)
}

async fn rpc(ctx: &AppContext, payload: Value) -> Value {
    let raw = payload.to_string();
    let resp = handle_json_rpc(ctx, &raw)
        .await
        .expect("expected JSON-RPC response");
    serde_json::from_str(&resp).expect("valid JSON response")
}

async fn call_tool_ok(ctx: &AppContext, id: i64, name: &str, args: Value) -> Value {
    let resp = rpc(
        ctx,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        }),
    )
    .await;
    assert_eq!(
        resp["result"]["isError"], false,
        "tool {name} failed: {resp}"
    );
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .expect("text content");
    serde_json::from_str(text).expect("tool JSON output")
}

async fn call_tool_err(ctx: &AppContext, id: i64, name: &str, args: Value) -> String {
    let resp = rpc(
        ctx,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        }),
    )
    .await;
    assert_eq!(
        resp["result"]["isError"], true,
        "expected error for {name}: {resp}"
    );
    resp["result"]["content"][0]["text"]
        .as_str()
        .expect("error text")
        .to_string()
}

#[tokio::test]
async fn jsonrpc_protocol_and_error_handling() {
    let (ctx, _dir) = make_ctx();

    // Negotiate each supported protocol version
    for ver in SUPPORTED_VERSIONS {
        let init = rpc(
            &ctx,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": ver }
            }),
        )
        .await;
        assert_eq!(init["result"]["protocolVersion"], *ver);
        assert_eq!(init["result"]["serverInfo"]["name"], "openform-mcp");
    }

    // Unsupported version falls back to latest
    let init_fallback = rpc(
        &ctx,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "initialize",
            "params": { "protocolVersion": "1999-01-01" }
        }),
    )
    .await;
    assert_eq!(init_fallback["result"]["protocolVersion"], PROTOCOL_VERSION);

    // Notification returns None
    let notif = handle_json_rpc(
        &ctx,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(),
    )
    .await;
    assert!(notif.is_none());

    // Ping
    let ping = rpc(&ctx, json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" })).await;
    assert_eq!(ping["result"], json!({}));

    // Tools list has all 19 tools
    let tools_res = rpc(
        &ctx,
        json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" }),
    )
    .await;
    let tools = tools_res["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(tools.len(), 19);

    // Resources list & templates list
    let res_list = rpc(
        &ctx,
        json!({ "jsonrpc": "2.0", "id": 5, "method": "resources/list" }),
    )
    .await;
    assert_eq!(res_list["result"]["resources"].as_array().unwrap().len(), 2);

    let tpl_list = rpc(
        &ctx,
        json!({ "jsonrpc": "2.0", "id": 6, "method": "resources/templates/list" }),
    )
    .await;
    assert_eq!(
        tpl_list["result"]["resourceTemplates"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // Parse error
    let parse_err: Value =
        serde_json::from_str(&handle_json_rpc(&ctx, "{bad json").await.unwrap()).unwrap();
    assert_eq!(parse_err["error"]["code"], -32700);

    // Invalid request
    let inv_req: Value = serde_json::from_str(&handle_json_rpc(&ctx, "42").await.unwrap()).unwrap();
    assert_eq!(inv_req["error"]["code"], -32600);

    // Unknown method
    let unknown = rpc(
        &ctx,
        json!({ "jsonrpc": "2.0", "id": 7, "method": "foo/bar" }),
    )
    .await;
    assert_eq!(unknown["error"]["code"], -32601);

    // Missing params.uri on resources/read
    let missing_uri = rpc(
        &ctx,
        json!({ "jsonrpc": "2.0", "id": 8, "method": "resources/read", "params": {} }),
    )
    .await;
    assert_eq!(missing_uri["error"]["code"], -32602);

    // Batch with mixed request and notification
    let batch = rpc(
        &ctx,
        json!([
            { "jsonrpc": "2.0", "method": "notifications/initialized" },
            { "jsonrpc": "2.0", "id": 10, "method": "ping" }
        ]),
    )
    .await;
    let arr = batch.as_array().expect("batch array");
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["id"], 10);
}

#[tokio::test]
async fn full_mcp_tools_and_resources_lifecycle() {
    let (ctx, dir) = make_ctx();

    // 1. create_form
    let created = call_tool_ok(
        &ctx,
        1,
        "create_form",
        json!({
            "title": "Client Intake",
            "description": "Onboarding questionnaire",
            "status": "published",
            "theme": "ocean",
            "questions": [
                { "id": "q1", "type": "short_text", "title": "Name", "required": true },
                { "id": "q2", "type": "rating", "title": "Readiness", "required": true, "minValue": 1, "maxValue": 5 },
                { "id": "q3", "type": "checkboxes", "title": "Goals", "options": ["Strength", "Cardio", "Mobility"] }
            ]
        }),
    )
    .await;
    let form_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["slug"], "client-intake");
    assert_eq!(
        created["public_url"],
        "https://forms.coachmax.training/f/client-intake"
    );

    // 2. get_form by slug and list_forms with filter
    let fetched = call_tool_ok(&ctx, 2, "get_form", json!({ "slug": "client-intake" })).await;
    assert_eq!(fetched["id"], form_id);
    assert_eq!(fetched["questions"].as_array().unwrap().len(), 3);

    let listed = call_tool_ok(
        &ctx,
        3,
        "list_forms",
        json!({ "status": "published", "search": "intake" }),
    )
    .await;
    assert_eq!(listed["total"], 1);

    // 3. add_question, update_question, delete_question
    let added = call_tool_ok(
        &ctx,
        4,
        "add_question",
        json!({
            "form_id": form_id,
            "index": 0,
            "question": { "id": "q0", "type": "email", "title": "Email", "required": false }
        }),
    )
    .await;
    assert_eq!(added["total_questions"], 4);

    let updated_q = call_tool_ok(
        &ctx,
        5,
        "update_question",
        json!({
            "form_id": form_id,
            "question_id": "q0",
            "title": "Email Address",
            "placeholder": "you@example.com"
        }),
    )
    .await;
    assert_eq!(updated_q["updated_question"]["title"], "Email Address");

    let deleted_q = call_tool_ok(
        &ctx,
        6,
        "delete_question",
        json!({ "form_id": form_id, "question_id": "q0" }),
    )
    .await;
    assert_eq!(deleted_q["remaining_questions"], 3);

    // 4. submit_response (by question title) + validation of missing required fields
    let err_missing = call_tool_err(
        &ctx,
        7,
        "submit_response",
        json!({ "slug": "client-intake", "answers": { "Name": "Alex" } }),
    )
    .await;
    assert!(err_missing.contains("Missing required answers: Readiness"));

    let r1 = call_tool_ok(
        &ctx,
        8,
        "submit_response",
        json!({
            "slug": "client-intake",
            "answers": { "Name": "Alex", "Readiness": 5, "Goals": ["Strength", "Mobility"] }
        }),
    )
    .await;
    let r1_id = r1["id"].as_str().unwrap().to_string();
    assert_eq!(r1["labeled_answers"]["Name"], "Alex");

    let r2 = call_tool_ok(
        &ctx,
        9,
        "submit_response",
        json!({
            "form_id": form_id,
            "answers": { "q1": "Sam, Jr.", "q2": 3, "q3": ["Cardio"] }
        }),
    )
    .await;
    let r2_id = r2["id"].as_str().unwrap().to_string();

    // 5. list_responses, get_response, get_form_summary, export_responses_csv
    let resp_list = call_tool_ok(
        &ctx,
        10,
        "list_responses",
        json!({ "form_id": form_id, "limit": 10, "offset": 0, "resolve_labels": true }),
    )
    .await;
    assert_eq!(resp_list["total"], 2);
    assert_eq!(resp_list["responses"].as_array().unwrap().len(), 2);

    let single_resp = call_tool_ok(&ctx, 11, "get_response", json!({ "id": r1_id })).await;
    assert_eq!(single_resp["labeled_answers"]["Readiness"], 5);

    let summary = call_tool_ok(&ctx, 12, "get_form_summary", json!({ "form_id": form_id })).await;
    assert_eq!(summary["total_responses"], 2);
    assert_eq!(summary["questions"][1]["numeric"]["average"], 4.0);
    assert_eq!(summary["questions"][1]["numeric"]["min"], 3.0);
    assert_eq!(summary["questions"][1]["numeric"]["max"], 5.0);
    assert_eq!(summary["questions"][1]["option_counts"]["5"], 1);
    assert_eq!(summary["questions"][1]["option_counts"]["3"], 1);
    assert_eq!(summary["questions"][2]["option_counts"]["Strength"], 1);

    let csv_res = call_tool_ok(
        &ctx,
        13,
        "export_responses_csv",
        json!({ "form_id": form_id }),
    )
    .await;
    assert_eq!(csv_res["row_count"], 2);
    let csv = csv_res["csv"].as_str().unwrap();
    assert!(csv.starts_with("response_id,submitted_at,Name,Readiness,Goals\n"));
    assert!(csv.contains("\"Sam, Jr.\""));
    assert!(csv.contains("Strength; Mobility"));

    // 6. Resources read: all 5 endpoints
    for uri in [
        "openform://stats".to_string(),
        "openform://forms".to_string(),
        format!("openform://forms/{form_id}"),
        "openform://forms/client-intake".to_string(),
        format!("openform://forms/{form_id}/responses"),
        format!("openform://forms/{form_id}/summary"),
    ] {
        let r = rpc(
            &ctx,
            json!({
                "jsonrpc": "2.0",
                "id": 14,
                "method": "resources/read",
                "params": { "uri": uri }
            }),
        )
        .await;
        assert_eq!(r["result"]["contents"][0]["mimeType"], "application/json");
        let parsed: Value =
            serde_json::from_str(r["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
        assert!(!parsed.is_null());
    }

    // 7. update_form (including null description) & set_form_status
    let updated_form = call_tool_ok(
        &ctx,
        15,
        "update_form",
        json!({ "id": form_id, "description": null, "theme": "forest" }),
    )
    .await;
    assert!(updated_form["description"].is_null());
    assert_eq!(updated_form["theme"], "forest");

    let closed = call_tool_ok(
        &ctx,
        16,
        "set_form_status",
        json!({ "id": form_id, "status": "closed" }),
    )
    .await;
    assert_eq!(closed["status"], "closed");

    let err_closed = call_tool_err(
        &ctx,
        17,
        "submit_response",
        json!({ "id": form_id, "answers": { "Name": "Late", "Readiness": 4 } }),
    )
    .await;
    assert!(err_closed.contains("not accepting responses"));

    // 8. duplicate_form
    let dup = call_tool_ok(&ctx, 18, "duplicate_form", json!({ "id": form_id })).await;
    assert_eq!(dup["title"], "Client Intake (Copy)");
    assert_eq!(dup["status"], "draft");
    assert_eq!(dup["slug"], "client-intake-copy");
    assert_ne!(dup["questions"][0]["id"], "q1");

    // 9. Local uploads: list_files (with pagination), delete_file, delete_form with delete_files
    let form_upload_dir = dir.path().join("uploads").join("uploads").join(&form_id);
    fs::create_dir_all(&form_upload_dir).unwrap();
    fs::write(form_upload_dir.join("a.pdf"), b"pdf-bytes").unwrap();
    fs::write(form_upload_dir.join("b.png"), b"png-bytes").unwrap();
    fs::write(form_upload_dir.join("c.txt"), b"txt-bytes").unwrap();

    let page1 = call_tool_ok(
        &ctx,
        19,
        "list_files",
        json!({ "form_id": form_id, "limit": 2 }),
    )
    .await;
    assert_eq!(page1["files"].as_array().unwrap().len(), 2);
    assert_eq!(page1["truncated"], true);
    let cursor = page1["cursor"].as_str().unwrap().to_string();

    let page2 = call_tool_ok(
        &ctx,
        20,
        "list_files",
        json!({ "form_id": form_id, "limit": 2, "cursor": cursor }),
    )
    .await;
    assert_eq!(page2["files"].as_array().unwrap().len(), 1);
    assert_eq!(page2["truncated"], false);

    let del_one = call_tool_ok(
        &ctx,
        21,
        "delete_file",
        json!({ "key": format!("uploads/{form_id}/c.txt") }),
    )
    .await;
    assert_eq!(del_one["deleted"], true);

    // 10. get_stats
    let stats = call_tool_ok(&ctx, 22, "get_stats", json!({})).await;
    assert_eq!(stats["total_forms"], 2);
    assert_eq!(stats["forms_by_status"]["closed"], 1);
    assert_eq!(stats["forms_by_status"]["draft"], 1);
    assert_eq!(stats["total_responses"], 2);
    assert_eq!(stats["uploaded_files_count"], 2);

    // 11. delete_response
    let del_resp = call_tool_ok(&ctx, 23, "delete_response", json!({ "id": r2_id })).await;
    assert_eq!(del_resp["deleted"], true);

    // 12. delete_form with delete_files: true
    let del_form = call_tool_ok(
        &ctx,
        24,
        "delete_form",
        json!({ "id": form_id, "delete_files": true }),
    )
    .await;
    assert_eq!(del_form["deleted"], true);
    assert_eq!(del_form["deleted_files"], 2);
}

#[test]
fn helpers_validation_slugify_csv_and_summary() {
    assert_eq!(slugify("Hello, World! 2026"), "hello-world-2026");

    let err = validate_question(&json!({ "type": "dropdown", "title": "Pick" }), None).unwrap_err();
    assert!(err.contains("requires an options array"));

    let err_type =
        validate_question(&json!({ "type": "bogus", "title": "X" }), Some(0)).unwrap_err();
    assert!(err_type.contains("Invalid question type"));

    assert_eq!(
        escape_csv_cell(Some(&json!("a, \"b\"\nc"))),
        "\"a, \"\"b\"\"\nc\""
    );
    assert_eq!(escape_csv_cell(Some(&json!(["x", "y"]))), "x; y");

    let form = Form {
        id: "f1".into(),
        user_id: "u1".into(),
        title: "T".into(),
        description: None,
        slug: "t".into(),
        status: "published".into(),
        theme: "minimal".into(),
        questions: vec![QuestionConfig {
            id: "q1".into(),
            question_type: "short_text".into(),
            title: "Note".into(),
            description: None,
            required: false,
            options: None,
            min_value: None,
            max_value: None,
            allowed_file_types: None,
            max_file_size: None,
            placeholder: None,
        }],
        thank_you_message: "ty".into(),
        created_at: "2026-01-01".into(),
        updated_at: "2026-01-01".into(),
    };
    let mut ans = serde_json::Map::new();
    ans.insert("q1".into(), json!("a, \"b\"\nc"));
    let responses = vec![FormResponse {
        id: "r1".into(),
        form_id: "f1".into(),
        submitted_at: "2026-01-02".into(),
        answers: ans,
    }];
    let csv = build_responses_csv(&form, &responses);
    assert_eq!(
        csv,
        "response_id,submitted_at,Note\nr1,2026-01-02,\"a, \"\"b\"\"\nc\""
    );

    let summary = build_form_summary(&form, &responses);
    assert_eq!(summary["total_responses"], 1);
    assert_eq!(summary["questions"][0]["answer_rate"], 100.0);
}

#[test]
fn d1_and_r2_payload_parsing() {
    // D1 success with rows
    let d1_ok = r#"{
        "success": true,
        "errors": [],
        "result": [{
            "success": true,
            "results": [{"id": "f1", "count": 3}],
            "meta": {"changes": 0}
        }]
    }"#;
    let outcome = parse_d1_response(d1_ok).unwrap();
    assert_eq!(outcome.rows.len(), 1);
    assert_eq!(outcome.rows[0]["count"], 3);
    assert_eq!(outcome.changes, 0);

    // D1 error envelope
    let d1_err = r#"{
        "success": false,
        "errors": [{"code": 7500, "message": "UNIQUE constraint failed: forms.user_id, forms.slug"}],
        "result": []
    }"#;
    let err = parse_d1_response(d1_err).unwrap_err();
    assert!(err.contains("UNIQUE constraint failed"));

    // R2 list response (array shape)
    let r2_arr = r#"{
        "success": true,
        "errors": [],
        "result": [
            {
                "key": "uploads/f1/doc.pdf",
                "size": 1024,
                "etag": "\"abc\"",
                "last_modified": "2026-01-01T00:00:00Z",
                "http_metadata": { "contentType": "application/pdf" }
            }
        ],
        "result_info": { "is_truncated": true, "cursor": "next-tok" }
    }"#;
    let listed = parse_r2_list_response(r2_arr).unwrap();
    assert_eq!(listed.objects.len(), 1);
    assert_eq!(listed.objects[0].key, "uploads/f1/doc.pdf");
    assert_eq!(
        listed.objects[0].content_type.as_deref(),
        Some("application/pdf")
    );
    assert!(listed.truncated);
    assert_eq!(listed.cursor.as_deref(), Some("next-tok"));

    // R2 list response (object-with-objects shape)
    let r2_obj = r#"{
        "success": true,
        "errors": [],
        "result": {
            "objects": [
                { "key": "uploads/f1/img.png", "size": 512, "etag": "e1", "uploaded": "2026-02-01T00:00:00Z" }
            ]
        },
        "result_info": { "is_truncated": false }
    }"#;
    let listed2 = parse_r2_list_response(r2_obj).unwrap();
    assert_eq!(listed2.objects.len(), 1);
    assert_eq!(listed2.objects[0].key, "uploads/f1/img.png");
    assert!(!listed2.truncated);
    assert!(listed2.cursor.is_none());

    // R2 key encoding preserves slashes and encodes special chars
    assert_eq!(
        encode_r2_object_key("uploads/form-1/my file (1).pdf"),
        "uploads/form-1/my%20file%20%281%29.pdf"
    );
}

#[test]
fn stdio_binary_smoke_test() {
    let bin = env!("CARGO_BIN_EXE_openform-mcp");
    let mut child = Command::new(bin)
        .args(["--sqlite-path", ":memory:"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn openform-mcp");

    {
        let stdin = child.stdin.as_mut().expect("stdin");
        writeln!(
            stdin,
            "{}",
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2025-06-18" }
            })
        )
        .unwrap();
        writeln!(
            stdin,
            "{}",
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
        )
        .unwrap();
        writeln!(
            stdin,
            "{}",
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })
        )
        .unwrap();
    }

    let output = child.wait_with_output().expect("wait child");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "expected 2 JSON-RPC responses, got: {stdout}"
    );

    let init: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");

    let tools: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(tools["id"], 2);
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 19);
}

#[tokio::test]
async fn all_tools_have_valid_mcp_annotations() {
    let (ctx, _dir) = make_ctx();
    let res = rpc(
        &ctx,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    )
    .await;
    let tools = res["result"]["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 19);

    let destructive_tools = [
        "delete_form",
        "delete_question",
        "delete_response",
        "delete_file",
    ];
    let read_only_tools = [
        "get_stats",
        "list_forms",
        "get_form",
        "list_responses",
        "get_response",
        "get_form_summary",
        "export_responses_csv",
        "list_files",
    ];

    for tool in tools {
        let name = tool["name"].as_str().expect("tool name");
        let ann = tool["annotations"]
            .as_object()
            .unwrap_or_else(|| panic!("tool '{name}' missing annotations"));
        let ro = ann["readOnlyHint"]
            .as_bool()
            .unwrap_or_else(|| panic!("tool '{name}' missing readOnlyHint"));
        let destructive = ann["destructiveHint"]
            .as_bool()
            .unwrap_or_else(|| panic!("tool '{name}' missing destructiveHint"));
        assert!(
            ann["idempotentHint"].is_boolean(),
            "tool '{name}' missing idempotentHint"
        );
        assert!(
            ann["openWorldHint"].is_boolean(),
            "tool '{name}' missing openWorldHint"
        );

        assert_eq!(
            destructive,
            destructive_tools.contains(&name),
            "unexpected destructiveHint for '{name}'"
        );
        assert_eq!(
            ro,
            read_only_tools.contains(&name),
            "unexpected readOnlyHint for '{name}'"
        );
    }
}

#[tokio::test]
async fn serve_stdio_enforces_line_size_cap() {
    use openform_mcp::mcp::{serve_stdio, MAX_STDIO_LINE_BYTES};
    use tokio::io::AsyncWriteExt;

    let (ctx, _dir) = make_ctx();
    let (mut client_write, server_read) = tokio::io::duplex(MAX_STDIO_LINE_BYTES + 65_536);
    let (server_write, client_read) = tokio::io::duplex(65_536);

    let server_task =
        tokio::spawn(async move { serve_stdio(&ctx, server_read, server_write).await });

    // 1. Valid ping request succeeds
    let ping = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "ping"
    }))
    .unwrap();
    client_write
        .write_all(format!("{ping}\n").as_bytes())
        .await
        .unwrap();

    // 2. Oversized line (> 2 MiB) returns -32600 error and closes cleanly
    let mut oversized = vec![b'a'; MAX_STDIO_LINE_BYTES + 128];
    oversized.push(b'\n');
    let _ = client_write.write_all(&oversized).await;
    drop(client_write);

    server_task.await.unwrap().unwrap();

    let mut output = String::new();
    tokio::io::AsyncReadExt::read_to_string(
        &mut tokio::io::BufReader::new(client_read),
        &mut output,
    )
    .await
    .unwrap();
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(lines.len(), 2, "expected 2 responses, got: {output}");

    let ok_resp: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(ok_resp["id"], 99);
    assert_eq!(ok_resp["result"], json!({}));

    let err_resp: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(err_resp["error"]["code"], -32600);
    assert!(
        err_resp["error"]["message"]
            .as_str()
            .unwrap()
            .contains("too large"),
        "unexpected error: {err_resp}"
    );
}
