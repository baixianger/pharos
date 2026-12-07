//! ACP diff block extraction and faithful rendering.
/// A diff content block: `{type:"diff", path, oldText, newText}` (cursor ACP).
///
/// ACP v1 (`evidence/docs/acp/v1-schema.md` §Diff) defines `newText` as the file
/// content after the modification and `oldText` as the original content (`null`
/// for a new file).
pub struct CapturedDiff<'a> {
    pub path: Option<&'a str>,
    pub old_text: Option<&'a str>,
    pub new_text: Option<&'a str>,
}

/// Extract the first captured diff content block from a tool update.
pub fn captured_diff(update: &serde_json::Value) -> Option<CapturedDiff<'_>> {
    let blocks = update.get("content")?.as_array()?;
    blocks.iter().find_map(|block| {
        if block.get("type").and_then(serde_json::Value::as_str) != Some("diff") {
            return None;
        }
        Some(CapturedDiff {
            path: block.get("path").and_then(serde_json::Value::as_str),
            old_text: block.get("oldText").and_then(serde_json::Value::as_str),
            new_text: block.get("newText").and_then(serde_json::Value::as_str),
        })
    })
}

/// True when the captured old side is the vendor's "file did not exist" marker.
pub fn is_new_file_marker(old_text: Option<&str>) -> bool {
    matches!(
        old_text.map(str::trim),
        Some("/dev/null") | Some("- /dev/null") | Some("-- /dev/null")
    )
}

/// Render the captured ACP `oldText`/`newText` pair as a whole-file unified diff.
///
/// ACP defines the pair as the old/new *file contents*, so a single hunk from
/// line 1 is the truthful rendering: no lines and no line numbers are invented.
/// A new file (`oldText` null, or the vendor's `/dev/null` marker) uses the
/// conventional `--- /dev/null` / `-0,0` header. Returns `None` when there is no
/// captured new content to render.
pub fn render_unified_diff(path: &str, diff: &CapturedDiff<'_>) -> Option<String> {
    let new_text = diff.new_text?;
    let old_text = if is_new_file_marker(diff.old_text) {
        None
    } else {
        diff.old_text
    };
    let old_lines: Vec<&str> = old_text
        .filter(|text| !text.is_empty())
        .map(|text| text.lines().collect())
        .unwrap_or_default();
    let new_lines: Vec<&str> = new_text.lines().collect();
    let mut rendered = String::new();
    if old_text.is_some() {
        rendered.push_str("--- ");
        rendered.push_str(path);
    } else {
        rendered.push_str("--- /dev/null");
    }
    rendered.push('\n');
    rendered.push_str("+++ ");
    rendered.push_str(path);
    rendered.push('\n');
    let old_start = if old_lines.is_empty() { 0 } else { 1 };
    let new_start = if new_lines.is_empty() { 0 } else { 1 };
    rendered.push_str(&format!(
        "@@ -{old_start},{} +{new_start},{} @@\n",
        old_lines.len(),
        new_lines.len()
    ));
    for line in &old_lines {
        rendered.push('-');
        rendered.push_str(line);
        rendered.push('\n');
    }
    for line in &new_lines {
        rendered.push('+');
        rendered.push_str(line);
        rendered.push('\n');
    }
    Some(rendered)
}
