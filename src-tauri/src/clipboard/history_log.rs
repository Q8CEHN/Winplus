//! WinV-plus 按天历史记录。
//!
//! 每次真实复制（不含本程序自身的粘贴写回）都追加到 `<exe 目录>\历史记录\YYYY-MM-DD.html`，
//! 日期按香港时间（UTC+8，无夏令时）划分，一天一个文件。文件是自包含的 HTML：
//! 文本/代码原样保留，图片以内嵌 base64 显示，用浏览器直接打开即可查看。
//! 保留天数跟随设置里的「保留周期」，超过的日期文件会被删除。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine;
use chrono::{DateTime, Duration, FixedOffset, NaiveDate, Utc};

use crate::clipboard::ClipboardPayload;
use crate::settings::{Retention, RetentionUnit};

/// 图片文件超过这个大小就只记路径，不内嵌，避免单日文件过大。
const MAX_EMBED_FILE_BYTES: u64 = 20 * 1024 * 1024;

/// 历史记录目录：exe 同级的「历史记录」文件夹。
pub fn history_dir() -> PathBuf {
    crate::core::paths::portable_root().join("历史记录")
}

fn hk_now() -> DateTime<FixedOffset> {
    let offset = FixedOffset::east_opt(8 * 3600).expect("valid UTC+8 offset");
    Utc::now().with_timezone(&offset)
}

/// 保留周期换算成「保留多少天的文件」；`None` = 永久保留。
fn keep_days(retention: &Retention) -> Option<i64> {
    if retention.value == 0 {
        return None;
    }
    let value = i64::from(retention.value);
    match retention.unit {
        RetentionUnit::Forever => None,
        RetentionUnit::Hours => Some(((value + 23) / 24).max(1)),
        RetentionUnit::Days => Some(value),
        RetentionUnit::Weeks => Some(value * 7),
        RetentionUnit::Months => Some(value * 30),
    }
}

fn last_hash_file() -> PathBuf {
    crate::core::paths::portable_root()
        .join("data")
        .join("state")
        .join("history-last-hash")
}

/// 追加一次复制到当天文件；失败只记日志，不影响正常入库。
/// `skip_if_same_as_last` 用于启动补记：与上一次写入的内容相同时不再重复写。
pub fn append(
    payload: &ClipboardPayload,
    source_app: Option<&str>,
    retention: &Retention,
    content_hash: &str,
    skip_if_same_as_last: bool,
) {
    let hash_file = last_hash_file();
    if skip_if_same_as_last {
        if let Ok(last) = fs::read_to_string(&hash_file) {
            if last.trim() == content_hash {
                prune_now(retention);
                return;
            }
        }
    }
    match append_inner(payload, source_app) {
        Ok(()) => {
            if let Some(parent) = hash_file.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&hash_file, content_hash);
        }
        Err(err) => log::warn!("history log: append failed: {err}"),
    }
    prune_now(retention);
}

fn append_inner(payload: &ClipboardPayload, source_app: Option<&str>) -> std::io::Result<()> {
    let Some(body) = render_body(payload) else {
        return Ok(());
    };

    let dir = history_dir();
    fs::create_dir_all(&dir)?;

    let now = hk_now();
    let date = now.format("%Y-%m-%d").to_string();
    let path = dir.join(format!("{date}.html"));
    let is_new = !path.exists();

    let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
    if is_new {
        file.write_all(render_header(&date).as_bytes())?;
    }

    let (kind_label, body_html) = body;
    let source = source_app
        .filter(|name| !name.trim().is_empty())
        .map(|name| format!(" · {}", escape_html(name)))
        .unwrap_or_default();
    let entry = format!(
        "<div class=\"item\"><div class=\"meta\">{time} · {kind}{source}</div>{body}</div>\n",
        time = now.format("%H:%M:%S"),
        kind = kind_label,
        source = source,
        body = body_html,
    );
    file.write_all(entry.as_bytes())?;
    Ok(())
}

fn render_body(payload: &ClipboardPayload) -> Option<(&'static str, String)> {
    match payload {
        ClipboardPayload::Text(text) => {
            if text.text.trim().is_empty() {
                return None;
            }
            Some(("文本", format!("<pre>{}</pre>", escape_html(&text.text))))
        }
        ClipboardPayload::Image(image) => {
            let encoded = base64::engine::general_purpose::STANDARD.encode(&image.bytes);
            Some((
                "图片",
                format!(
                    "<div class=\"dim\">{w} × {h}</div><img src=\"data:image/png;base64,{data}\">",
                    w = image.width,
                    h = image.height,
                    data = encoded,
                ),
            ))
        }
        ClipboardPayload::Files(files) => {
            if files.is_empty() {
                return None;
            }
            let mut html = String::new();
            for path in files {
                html.push_str(&format!("<div class=\"path\">{}</div>", escape_html(path)));
                if let Some(img) = embed_image_file(Path::new(path)) {
                    html.push_str(&img);
                }
            }
            Some(("图片文件", html))
        }
    }
}

fn embed_image_file(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_EMBED_FILE_BYTES {
        return None;
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        _ => return None,
    };
    let bytes = fs::read(path).ok()?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("<img src=\"data:{mime};base64,{encoded}\">"))
}

fn render_header(date: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\
<title>剪贴板记录 {date}</title>\
<style>\
body{{font-family:\"Microsoft YaHei UI\",\"Segoe UI\",sans-serif;background:#f3f4f6;color:#1f2328;margin:0;padding:24px;}}\
h1{{font-size:18px;margin:0 0 16px;}}\
.item{{background:#fff;border:1px solid #e5e7eb;border-radius:10px;padding:12px 14px;margin:0 0 12px;}}\
.meta{{color:#6b7280;font-size:12px;margin-bottom:6px;}}\
pre{{white-space:pre-wrap;word-break:break-word;margin:0;font-family:Consolas,\"Microsoft YaHei UI\",monospace;font-size:13px;line-height:1.5;}}\
img{{max-width:100%;border-radius:6px;margin-top:6px;display:block;}}\
.dim,.path{{color:#6b7280;font-size:12px;word-break:break-all;}}\
</style></head><body>\
<h1>{date} 剪贴板记录（香港时间，按复制先后排列）</h1>\n"
    )
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

/// 删除超出保留天数的日期文件（今天算第 1 天）。
pub fn prune_now(retention: &Retention) {
    let Some(days) = keep_days(retention) else {
        return;
    };
    let today = hk_now().date_naive();
    let Some(oldest_kept) = today.checked_sub_signed(Duration::days(days - 1)) else {
        return;
    };

    let Ok(entries) = fs::read_dir(history_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(stem) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".html"))
        else {
            continue;
        };
        let Ok(date) = NaiveDate::parse_from_str(stem, "%Y-%m-%d") else {
            continue;
        };
        if date < oldest_kept {
            if let Err(err) = fs::remove_file(&path) {
                log::warn!("history log: remove {path:?} failed: {err}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_days_follows_retention() {
        let r = |value, unit| Retention { value, unit };
        assert_eq!(keep_days(&r(30, RetentionUnit::Days)), Some(30));
        assert_eq!(keep_days(&r(0, RetentionUnit::Days)), None);
        assert_eq!(keep_days(&r(1, RetentionUnit::Months)), Some(30));
        assert_eq!(keep_days(&r(5, RetentionUnit::Forever)), None);
    }

    #[test]
    fn escape_html_escapes_markup() {
        assert_eq!(escape_html("<a href=\"x\">&</a>"), "&lt;a href=&quot;x&quot;&gt;&amp;&lt;/a&gt;");
    }
}
