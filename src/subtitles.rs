// SRT / VTT 解析、预览取词、输出时间轴重映射。
use crate::model::Block;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct SubEntry {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// 解析 "HH:MM:SS,mmm" / "MM:SS.mmm" 等时间戳。
pub fn parse_timestamp(s: &str) -> Option<f64> {
    let s = s.trim();
    let (main, frac) = if let Some(i) = s.find(['.', ',']) {
        (&s[..i], Some(&s[i + 1..]))
    } else {
        (s, None)
    };
    let parts: Vec<&str> = main.split(':').collect();
    if parts.is_empty() || parts.len() > 3 || parts.iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let nums: Vec<f64> = parts.iter().map(|p| p.parse::<f64>().ok()).collect::<Option<Vec<_>>>()?;
    let mut secs = match nums.len() {
        3 => nums[0] * 3600.0 + nums[1] * 60.0 + nums[2],
        2 => nums[0] * 60.0 + nums[1],
        _ => nums[0],
    };
    if let Some(f) = frac {
        if !f.is_empty() {
            let digits = f.len().min(6);
            let v: f64 = f.parse().ok()?;
            secs += v / 10f64.powi(digits as i32);
        }
    }
    Some(secs)
}

pub fn parse_subtitle(data: &str) -> Vec<SubEntry> {
    let data = data.replace("\r\n", "\n").replace('\r', "\n");
    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    for line in data.split('\n') {
        if line.trim().is_empty() {
            if !cur.is_empty() {
                groups.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(line.to_string());
        }
    }
    if !cur.is_empty() {
        groups.push(cur);
    }
    let mut entries = Vec::new();
    for g in groups {
        let Some(idx) = g.iter().position(|l| l.contains("-->")) else { continue };
        let mut parts = g[idx].split("-->");
        let Some(a) = parts.next() else { continue };
        let Some(b) = parts.next() else { continue };
        // VTT 时间戳可能带设置项，如 "00:00:01.000 align:start"
        let a = a.split_whitespace().next().unwrap_or("");
        let b = b.split_whitespace().next().unwrap_or("");
        let (Some(start), Some(end)) = (parse_timestamp(a), parse_timestamp(b)) else { continue };
        if end <= start {
            continue;
        }
        let text = g.iter().skip(idx + 1).filter(|l| !l.trim().is_empty())
            .map(|l| l.trim().to_string()).collect::<Vec<_>>().join("\n");
        if text.is_empty() {
            continue;
        }
        entries.push(SubEntry { start, end, text });
    }
    entries.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap());
    entries
}

pub fn load(path: &Path) -> Result<Vec<SubEntry>, String> {
    let data = std::fs::read_to_string(path).map_err(|e| format!("读取字幕失败: {}", e))?;
    Ok(parse_subtitle(&data))
}

pub fn active_at(entries: &[SubEntry], t: f64) -> Vec<SubEntry> {
    entries.iter().filter(|e| e.start <= t && t < e.end).cloned().collect()
}

/// 预览用：只保留覆盖 t 的字幕，并把时间平移到 [0, ...)，
/// 以便配合 `ffmpeg -ss t -i video` 后 pts 从 0 开始的时间轴。
pub fn shift_for_preview(entries: &[SubEntry], t: f64) -> Vec<SubEntry> {
    active_at(entries, t).into_iter().map(|mut e| {
        e.start -= t;
        e.end -= t;
        e
    }).collect()
}

/// 将源时间轴字幕映射到拼接后的输出时间轴。
pub fn remap_for_output(entries: &[SubEntry], kept: &[Block]) -> Vec<SubEntry> {
    let mut out = Vec::new();
    let mut offset = 0.0f64;
    for b in kept {
        let mut overlaps: Vec<(usize, f64, f64)> = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            let s = e.start.max(b.start);
            let en = e.end.min(b.end);
            if s + 1e-4 < en {
                overlaps.push((i, s, en));
            }
        }
        for (i, s, en) in overlaps {
            out.push(SubEntry {
                start: offset + (s - b.start),
                end: offset + (en - b.start),
                text: entries[i].text.clone(),
            });
        }
        offset += b.duration();
    }
    out
}

/// 限制字幕最多显示的行数：超出时只保留前 max 行，并在末行末尾补 "..."。
pub fn limit_lines(text: &str, max: i32) -> String {
    if max <= 0 { return text.to_string(); }
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max as usize { return text.to_string(); }
    let mut out = lines[..max as usize].join("\n");
    out.push_str("...");
    out
}

/// 就地应用行数限制到一组字幕条目。
pub fn apply_line_limit(entries: &mut [SubEntry], max: i32) {
    for e in entries.iter_mut() {
        e.text = limit_lines(&e.text, max);
    }
}

pub fn format_timestamp(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as i64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, (ms / 60_000) % 60, (ms / 1000) % 60, ms % 1000)
}

pub fn write_srt(path: &Path, entries: &[SubEntry]) -> Result<(), String> {
    let mut content = String::new();
    for (i, e) in entries.iter().enumerate() {
        content.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1, format_timestamp(e.start), format_timestamp(e.end), e.text));
    }
    std::fs::write(path, content).map_err(|e| format!("写入字幕失败: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_srt_and_vtt() {
        let srt = "1\n00:00:01,000 --> 00:00:02,000\nhello\n\n2\n00:01.500 --> 00:03.000\nworld\n";
        let e = parse_subtitle(srt);
        assert_eq!(e.len(), 2);
        assert!((e[1].start - 1.5).abs() < 1e-6);
        assert_eq!(e[0].text, "hello");
        let vtt = "WEBVTT\n\n00:00:04.000 --> 00:00:05.000 align:start\nhi\n";
        assert_eq!(parse_subtitle(vtt).len(), 1);
    }

    #[test]
    fn shift_and_remap() {
        let entries = vec![SubEntry { start: 1.0, end: 3.0, text: "a".into() }];
        let s = shift_for_preview(&entries, 1.5);
        // 字幕在 -0.5s 已开始，seek 后起点为负是正确行为
        assert!((s[0].start + 0.5).abs() < 1e-6 && (s[0].end - 1.5).abs() < 1e-6);
        let kept = vec![Block::new(0.0, 2.0), Block::new(5.0, 8.0)];
        let out = remap_for_output(&entries, &kept);
        assert_eq!(out.len(), 1);
        assert!((out[0].start - 1.0).abs() < 1e-6 && (out[0].end - 2.0).abs() < 1e-6);
    }

    #[test]
    fn srt_timestamp() {
        assert_eq!(format_timestamp(3661.005), "01:01:01,005");
    }

    #[test]
    fn line_limit_truncates_with_ellipsis() {
        assert_eq!(limit_lines("甲\n乙", 2), "甲\n乙");
        assert_eq!(limit_lines("甲\n乙\n丙", 2), "甲\n乙...");
        assert_eq!(limit_lines("甲\n乙\n丙", 1), "甲...");
        assert_eq!(limit_lines("甲\n乙\n丙", 0), "甲\n乙\n丙");
        let mut es = vec![SubEntry { start: 0.0, end: 1.0, text: "甲\n乙\n丙".into() }];
        apply_line_limit(&mut es, 2);
        assert_eq!(es[0].text, "甲\n乙...");
    }
}
