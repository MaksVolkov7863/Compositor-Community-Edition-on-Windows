use compositor_format::encode_png;
use compositor_mcp::{handle_jsonrpc_line, MCP_PROTOCOL_VERSION, SERVER_NAME};
use serde_json::json;

#[test]
fn test_mcp_initialize_list_and_tool_calls() {
    // 1. initialize
    let init = handle_jsonrpc_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": MCP_PROTOCOL_VERSION }
        })
        .to_string(),
    )
    .expect("initialize response");
    assert!(init.error.is_none());
    let init_res = init.result.expect("init result");
    assert_eq!(init_res["serverInfo"]["name"], SERVER_NAME);

    // 2. notification returns None
    let notif = handle_jsonrpc_line(
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        })
        .to_string(),
    );
    assert!(notif.is_none());

    // 3. tools/list lists all 8 tools
    let list = handle_jsonrpc_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        })
        .to_string(),
    )
    .expect("tools/list response");
    let tools = list.result.expect("tools result")["tools"]
        .as_array()
        .expect("tools array")
        .len();
    assert_eq!(tools, 8);

    // 4. End-to-end tool calls in temp directory: create_comp -> inspect_comp -> apply_filter (PNG -> WebP) -> export_gif
    let tmp = std::env::temp_dir().join("compositor_mcp_test");
    let _ = std::fs::create_dir_all(&tmp);
    let comp_path = tmp.join("demo.comp");
    let png_path = tmp.join("in.png");
    let webp_path = tmp.join("out.webp");
    let gif_path = tmp.join("anim.gif");

    let create = handle_jsonrpc_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "create_comp",
                "arguments": {
                    "outputPath": comp_path.to_string_lossy(),
                    "width": 16,
                    "height": 16
                }
            }
        })
        .to_string(),
    )
    .expect("create_comp response");
    assert_eq!(create.result.as_ref().unwrap()["isError"], false);

    let inspect = handle_jsonrpc_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "inspect_comp",
                "arguments": { "path": comp_path.to_string_lossy() }
            }
        })
        .to_string(),
    )
    .expect("inspect_comp response");
    assert_eq!(inspect.result.as_ref().unwrap()["isError"], false);
    let inspect_text = inspect.result.unwrap()["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(inspect_text.contains("\"version\": 25"));

    // Write sample PNG and apply Pixelate -> WebP
    let rgba = [200u8, 80, 40, 255].repeat(8 * 8);
    std::fs::write(&png_path, encode_png(&rgba, 8, 8).unwrap()).unwrap();

    let filt = handle_jsonrpc_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "apply_filter",
                "arguments": {
                    "inputPath": png_path.to_string_lossy(),
                    "outputPath": webp_path.to_string_lossy(),
                    "filter": "pixelate",
                    "params": { "cellSize": 4 }
                }
            }
        })
        .to_string(),
    )
    .expect("apply_filter response");
    assert_eq!(filt.result.as_ref().unwrap()["isError"], false);
    assert!(webp_path.exists());

    let gif = handle_jsonrpc_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "export_gif",
                "arguments": {
                    "framePaths": [png_path.to_string_lossy(), png_path.to_string_lossy()],
                    "outputPath": gif_path.to_string_lossy(),
                    "delayMs": 120
                }
            }
        })
        .to_string(),
    )
    .expect("export_gif response");
    assert_eq!(gif.result.as_ref().unwrap()["isError"], false);
    assert!(gif_path.exists());

    // 5. resources/read
    let res = handle_jsonrpc_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "resources/read",
            "params": { "uri": "compositor://capabilities" }
        })
        .to_string(),
    )
    .expect("resources/read response");
    assert!(res.error.is_none());

    let _ = std::fs::remove_dir_all(&tmp);
}
