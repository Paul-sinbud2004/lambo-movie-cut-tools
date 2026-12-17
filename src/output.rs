// 输出配置与 ffmpeg 输出管线。
use crate::model::{Block, ConcatMode, Settings, VideoSource};
use crate::subtitles::{self, SubEntry};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutputMode {
    None,
    Embed,
    New,
    Both,
}

impl OutputMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            OutputMode::None => "不处理字幕",
            OutputMode::Embed => "嵌入字幕",
            OutputMode::New => "输出新字幕文件",
            OutputMode::Both => "两者都做",
        }
    }
    pub fn from_index(i: u32) -> Self {
        match i {
            0 => OutputMode::Embed,
            1 => OutputMode::New,
            2 => OutputMode::Both,
            _ => OutputMode::None,
        }
    }
    pub fn needs_video(&self) -> bool {
        matches!(self, OutputMode::Embed | OutputMode::Both)
    }
    pub fn needs_file(&self) -> bool {
        matches!(self, OutputMode::New | OutputMode::Both)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    Original,
    High,
    Medium,
    Low,
    Streaming,
    Mobile,
    Compact,
}

impl Quality {
    pub fn all() -> &'static [Quality] {
        &[Quality::Original, Quality::High, Quality::Medium, Quality::Low,
          Quality::Streaming, Quality::Mobile, Quality::Compact]
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Quality::Original => "原画质",
            Quality::High => "高质量",
            Quality::Medium => "一般质量",
            Quality::Low => "高压缩",
            Quality::Streaming => "适合流媒体",
            Quality::Mobile => "适合手机",
            Quality::Compact => "小体积",
        }
    }
    pub fn from_index(i: u32) -> Self {
        Quality::all().get(i as usize).copied().unwrap_or(Quality::Original)
    }
    /// (crf, preset, 最大高度, faststart)
    fn params(&self) -> (&'static str, &'static str, Option<i32>, bool) {
        match self {
            Quality::Original => ("16", "veryfast", None, false),
            Quality::High => ("18", "slow", None, false),
            Quality::Medium => ("23", "medium", None, false),
            Quality::Low => ("28", "veryfast", None, false),
            Quality::Streaming => ("20", "medium", None, true),
            Quality::Mobile => ("24", "medium", Some(720), true),
            Quality::Compact => ("30", "veryfast", Some(540), true),
        }
    }
}

/// 自定义输出参数（覆盖快速模板）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CustomParams {
    pub enabled: bool,
    pub vcodec: String,
    pub crf: String,
    pub preset: String,
    pub audio_bitrate: String,
    pub max_height: i32,
    pub extra: String,
}

impl Default for CustomParams {
    fn default() -> Self {
        CustomParams {
            enabled: false,
            vcodec: "libx264".into(),
            crf: "23".into(),
            preset: "medium".into(),
            audio_bitrate: "160k".into(),
            max_height: 0,
            extra: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OutputOptions {
    pub mode: OutputMode,
    pub quality: Quality,
    pub custom: CustomParams,
    pub out_dir: PathBuf,
    pub filename: String,
}

impl Default for OutputOptions {
    fn default() -> Self {
        OutputOptions {
            mode: OutputMode::Embed,
            quality: Quality::High,
            custom: CustomParams::default(),
            out_dir: PathBuf::from("."),
            filename: String::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct OutputRequest {
    pub video: VideoSource,
    pub blocks: Vec<Block>,
    pub subs: Vec<SubEntry>,
    pub settings: Settings,
    pub options: OutputOptions,
}

/// 字幕重映射到输出时间轴，并应用最多显示行数限制。
pub fn remap_subs(req: &OutputRequest) -> Vec<SubEntry> {
    let mut out = subtitles::remap_for_output(&req.subs, &req.blocks);
    subtitles::apply_line_limit(&mut out, req.settings.subtitle.max_lines);
    out
}

pub fn output_duration(req: &OutputRequest) -> f64 {
    req.blocks.iter().map(|b| b.duration()).sum()
}

fn f(v: f64) -> String {
    format!("{:.6}", v)
}

fn escape_filter_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "\\\\").replace(':', "\\:").replace('\'', "\\'")
}

/// 把 #RRGGBB 转成 ffmpeg 滤镜可用的 0xRRGGBB；非法值退回 black。
fn ffmpeg_color(hex: &str) -> String {
    let digits = hex.trim().trim_start_matches('#');
    if digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("0x{}", digits.to_uppercase())
    } else {
        "black".into()
    }
}

/// 构建 filter_complex：剪切 + 拼接方式 + 字幕叠加。
fn build_filter_complex(req: &OutputRequest, srt: Option<&Path>) -> (String, String, Option<String>) {
    let s = &req.settings;
    let audio = req.video.has_audio;
    let n = req.blocks.len();
    let mut parts: Vec<String> = Vec::new();
    let transition = s.transition_sec.max(0.1);
    let blank = s.blank_sec.max(0.0);
    let max_h = if req.options.custom.enabled {
        req.options.custom.max_height
    } else {
        req.options.quality.params().2.unwrap_or(0)
    };
    let scale = if max_h > 0 {
        let max_w = (max_h * 16 / 9) & !1;
        format!(",scale=w='min(iw\\,{})':h=-2,setsar=1", max_w)
    } else {
        String::new()
    };

    for (i, b) in req.blocks.iter().enumerate() {
        let len = b.duration();
        let mut v = format!("[0:v]trim=start={}:end={},setpts=PTS-STARTPTS{}", f(b.start), f(b.end), scale);
        match s.concat_mode {
            ConcatMode::Fade => {
                let d = transition.min(len / 2.0).max(0.05);
                v.push_str(&format!(",fade=t=in:st=0:d={},fade=t=out:st={}:d={}", f(d), f(len - d), f(d)));
            }
            ConcatMode::Blank => {
                v.push_str(&format!(",tpad=stop_mode=add:stop_duration={}:color={}",
                    f(blank), ffmpeg_color(&s.blank_color)));
            }
            _ => {}
        }
        parts.push(format!("{}[v{}]", v, i));
        if audio {
            let mut a = format!("[0:a]atrim=start={}:end={},asetpts=PTS-STARTPTS", f(b.start), f(b.end));
            match s.concat_mode {
                ConcatMode::Fade => {
                    let d = transition.min(len / 2.0).max(0.05);
                    a.push_str(&format!(",afade=t=in:st=0:d={},afade=t=out:st={}:d={}", f(d), f(len - d), f(d)));
                }
                ConcatMode::Blank => {
                    a.push_str(&format!(",apad=pad_dur={}", f(blank)));
                }
                _ => {}
            }
            parts.push(format!("{}[a{}]", a, i));
        }
    }

    let mut last_v = "v0".to_string();
    let mut last_a = if audio { Some("a0".to_string()) } else { None };
    match s.concat_mode {
        ConcatMode::Crossfade | ConcatMode::Slide => {
            let kind = if s.concat_mode == ConcatMode::Crossfade { "fade" } else { "slideleft" };
            let mut acc = req.blocks[0].duration();
            for i in 1..n {
                let d = transition.min(req.blocks[i - 1].duration() / 2.0).min(req.blocks[i].duration() / 2.0).max(0.05);
                let offset = acc - (i as f64) * d;
                let outv = format!("vx{}", i);
                parts.push(format!("[{}][v{}]xfade=transition={}:duration={}:offset={}[{}]",
                    last_v, i, kind, f(d), f(offset), outv));
                last_v = outv;
                if let Some(ref a) = last_a {
                    let outa = format!("ax{}", i);
                    parts.push(format!("[{}][a{}]acrossfade=d={}:c1=tri:c2=tri[{}]", a, i, f(d), outa));
                    last_a = Some(outa);
                }
                acc += req.blocks[i].duration();
            }
        }
        _ => {
            let mut inputs = String::new();
            for i in 0..n {
                inputs.push_str(&format!("[v{}]", i));
                if audio {
                    inputs.push_str(&format!("[a{}]", i));
                }
            }
            let va = if audio { 1 } else { 0 };
            let aout = if audio { "[aout]" } else { "" };
            parts.push(format!("{}concat=n={}:v=1:a={}[vcat]{}", inputs, n, va, aout));
            last_v = "vcat".to_string();
            last_a = if audio { Some("aout".to_string()) } else { None };
        }
    }

    let mut final_v = last_v;
    if let Some(p) = srt {
        let outv = "vsub";
        parts.push(format!("[{}]subtitles=filename='{}':force_style='{}'[{}]",
            final_v, escape_filter_path(p), s.subtitle.force_style(), outv));
        final_v = outv.to_string();
    }
    (parts.join(";"), final_v, last_a)
}

/// 输出控制句柄：用于请求强制中止。
#[derive(Clone, Default)]
pub struct OutputController {
    cancel: Arc<AtomicBool>,
}

impl OutputController {
    pub fn new() -> Self {
        Self { cancel: Arc::new(AtomicBool::new(false)) }
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

/// 输出过程的结果：区分完成、中止和失败。
#[derive(Clone, Debug)]
pub enum OutputResult {
    Done(PathBuf),
    Cancelled,
    Failed(String),
}

/// 执行输出并上报进度（0..=100），可通过 controller 强制中止。
/// 中止或失败时删除未完成的视频与字幕文件。
pub fn run_output_with_progress(
    req: OutputRequest,
    on_progress: impl Fn(f64),
    controller: &OutputController,
) -> OutputResult {
    if req.blocks.is_empty() {
        return OutputResult::Failed("没有可输出的片段，请先选择保留段落".into());
    }
    let o = &req.options;
    if let Err(e) = std::fs::create_dir_all(&o.out_dir) {
        return OutputResult::Failed(format!("创建输出目录失败: {}", e));
    }

    let stem = if o.filename.trim().is_empty() {
        req.video.path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "output".into()) + "_cut"
    } else {
        o.filename.trim().trim_end_matches(".mp4").to_string()
    };
    let out_path = o.out_dir.join(format!("{}.mp4", stem));
    let srt_path = o.out_dir.join(format!("{}.srt", stem));
    let temp_srt = std::env::temp_dir().join("movie_cut_embed.srt");

    let mapped = remap_subs(&req);
    let need_video_srt = o.mode.needs_video() && !mapped.is_empty();
    let embed_srt = if need_video_srt {
        match subtitles::write_srt(&temp_srt, &mapped) {
            Ok(_) => Some(temp_srt.as_path()),
            Err(e) => return OutputResult::Failed(e),
        }
    } else {
        None
    };
    let wrote_srt = o.mode.needs_file() && !mapped.is_empty();
    if wrote_srt {
        if let Err(e) = subtitles::write_srt(&srt_path, &mapped) {
            return OutputResult::Failed(e);
        }
    }

    let (filter, video_label, audio_label) = build_filter_complex(&req, embed_srt);
    let (crf, preset, _, faststart) = if o.custom.enabled {
        (&o.custom.crf[..], &o.custom.preset[..], o.custom.max_height, false)
    } else {
        let (c, p, h, fs) = o.quality.params();
        (c, p, h.unwrap_or(0), fs)
    };

    let mut cmd = Command::new("ffmpeg");
    cmd.arg("-y").arg("-loglevel").arg("error")
        .arg("-nostats").arg("-progress").arg("pipe:1")
        .arg("-i").arg(&req.video.path)
        .arg("-filter_complex").arg(filter)
        .arg("-map").arg(format!("[{}]", video_label));
    if let Some(a) = audio_label {
        cmd.arg("-map").arg(format!("[{}]", a));
    } else {
        cmd.arg("-an");
    }

    if o.custom.enabled {
        cmd.arg("-c:v").arg(&o.custom.vcodec);
        if !crf.is_empty() {
            cmd.arg("-crf").arg(crf);
        }
        if !preset.is_empty() {
            cmd.arg("-preset").arg(preset);
        }
        cmd.arg("-c:a").arg("aac").arg("-b:a").arg(&o.custom.audio_bitrate);
        for token in o.custom.extra.split_whitespace() {
            cmd.arg(token);
        }
    } else {
        cmd.arg("-c:v").arg("libx264").arg("-crf").arg(crf).arg("-preset").arg(preset)
            .arg("-pix_fmt").arg("yuv420p")
            .arg("-c:a").arg("aac").arg("-b:a").arg(&req.settings.audio_bitrate);
        if faststart {
            cmd.arg("-movflags").arg("+faststart");
        }
    }
    cmd.arg(&out_path);

    let mut child = match cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => return OutputResult::Failed(format!("无法启动 ffmpeg: {}", e)),
    };
    let stdout = match child.stdout.take() {
        Some(s) => s,
        None => return OutputResult::Failed("无法读取 ffmpeg 进度".into()),
    };
    let child = Arc::new(Mutex::new(Some(child)));
    let done = Arc::new(AtomicBool::new(false));

    // 监控取消请求：置位后立即 kill 子进程
    {
        let ch = child.clone();
        let ctrl = controller.clone();
        let done = done.clone();
        std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                if ctrl.is_cancelled() {
                    if let Ok(mut guard) = ch.lock() {
                        if let Some(c) = guard.as_mut() {
                            let _ = c.kill();
                            let _ = c.wait();
                        }
                    }
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
    }

    // 解析 -progress 输出：out_time_ms 单位为微秒
    let expected = output_duration(&req).max(0.001);
    let mut last_pct = 0.0f64;
    for line in BufReader::new(stdout).lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        if let Some(v) = line.strip_prefix("out_time_ms=") {
            if let Ok(micros) = v.trim().parse::<f64>() {
                let pct = (micros / 1_000_000.0 / expected * 100.0).min(99.0);
                if pct > last_pct {
                    last_pct = pct;
                    on_progress(pct);
                }
            }
        } else if line == "progress=end" {
            last_pct = 100.0;
            on_progress(100.0);
        }
    }
    done.store(true, Ordering::SeqCst);
    let _ = last_pct;

    let out = {
        let mut guard = match child.lock() {
            Ok(g) => g,
            Err(_) => return OutputResult::Failed("输出进程状态异常".into()),
        };
        match guard.take() {
            Some(c) => match c.wait_with_output() {
                Ok(o) => o,
                Err(e) => return OutputResult::Failed(format!("等待 ffmpeg 失败: {}", e)),
            },
            None => return OutputResult::Failed("输出进程已退出".into()),
        }
    };

    let cleanup = |wrote_srt: bool, srt_path: &Path, out_path: &Path, temp: &Path| {
        let _ = std::fs::remove_file(out_path);
        if wrote_srt {
            let _ = std::fs::remove_file(srt_path);
        }
        let _ = std::fs::remove_file(temp);
    };

    if controller.is_cancelled() {
        cleanup(wrote_srt, &srt_path, &out_path, &temp_srt);
        return OutputResult::Cancelled;
    }
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = err.lines().rev().take(8).collect::<Vec<_>>().join("\n");
        cleanup(wrote_srt, &srt_path, &out_path, &temp_srt);
        return OutputResult::Failed(format!("ffmpeg 输出失败: {}", msg));
    }

    on_progress(100.0);
    OutputResult::Done(out_path)
}

/// 同步执行输出（供测试与简单调用使用）。
#[allow(dead_code)]
pub fn run_output(req: OutputRequest) -> Result<PathBuf, String> {
    match run_output_with_progress(req, |_| {}, &OutputController::new()) {
        OutputResult::Done(p) => Ok(p),
        OutputResult::Failed(e) => Err(e),
        OutputResult::Cancelled => Err("输出已中止".into()),
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, Settings, VideoSource};
    use crate::subtitles::SubEntry;
    use std::process::Command;

    fn ensure_video() -> PathBuf {
        let dir = std::env::temp_dir().join("movie_cut_test");
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("src.mp4");
        if !p.exists() {
            let ok = Command::new("ffmpeg").arg("-y").arg("-loglevel").arg("error")
                .args(["-f", "lavfi", "-i", "testsrc=duration=12:size=320x180:rate=25",
                       "-f", "lavfi", "-i", "sine=frequency=440:duration=12",
                       "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"])
                .arg(&p).status().map(|s| s.success()).unwrap_or(false);
            assert!(ok, "无法生成测试视频");
        }
        p
    }

    fn request(path: PathBuf, mode: OutputMode, concat: ConcatMode, name: &str) -> OutputRequest {
        let out = std::env::temp_dir().join("movie_cut_test").join(name);
        let _ = std::fs::remove_dir_all(&out);
        OutputRequest {
            video: VideoSource { path, duration: 12.0, fps: 25.0, width: 320, height: 180, has_audio: true },
            blocks: vec![Block::new(0.0, 3.0), Block::new(5.0, 8.0)],
            subs: vec![
                SubEntry { start: 1.0, end: 2.0, text: "甲".into() },
                SubEntry { start: 6.0, end: 7.0, text: "乙".into() },
            ],
            settings: Settings { concat_mode: concat, ..Settings::default() },
            options: OutputOptions {
                mode, quality: Quality::Medium, custom: CustomParams::default(),
                out_dir: out, filename: String::new(),
            },
        }
    }

    fn check(name: &str, mode: OutputMode, concat: ConcatMode) {
        let p = ensure_video();
        let req = request(p, mode, concat, name);
        let out_dir = req.options.out_dir.clone();
        match run_output(req) {
            Ok(video) => {
                assert!(video.exists() && std::fs::metadata(&video).unwrap().len() > 1000, "{}: 视频无效", name);
                let probe = Command::new("ffprobe").arg("-v").arg("error")
                    .arg("-show_entries").arg("format=duration")
                    .arg("-of").arg("csv=p=0").arg(&video).output().unwrap();
                let dur: f64 = String::from_utf8_lossy(&probe.stdout).trim().parse().unwrap_or(0.0);
                assert!((dur - 6.0).abs() < 1.5, "{}: 时长 {} 异常", name, dur);
                if mode.needs_file() {
                    let srt = out_dir.join("src_cut.srt");
                    assert!(srt.exists(), "{}: 字幕文件缺失", name);
                    let txt = std::fs::read_to_string(srt).unwrap();
                    assert!(txt.contains("甲") && txt.contains("乙"), "{}: 字幕内容异常", name);
                }
            }
            Err(e) => panic!("{} 输出失败: {}", name, e),
        }
    }

    #[test]
    fn blank_color_and_line_limit() {
        let dir = std::env::temp_dir().join("mc_blank_color_test");
        let mut req = request(dir.join("no_video.mp4"), OutputMode::None, ConcatMode::Blank, "t_filter");
        req.settings.blank_color = "#FF8800".into();
        req.settings.subtitle.max_lines = 1;
        let (filter, _, _) = build_filter_complex(&req, None);
        assert!(filter.contains("tpad=stop_mode=add:stop_duration=0.500000:color=0xFF8800"),
            "空白拼接应使用所选颜色: {}", filter);
        assert_eq!(ffmpeg_color("#000000"), "0x000000");
        assert_eq!(ffmpeg_color("bad"), "black");
        req.subs = vec![SubEntry { start: 1.0, end: 2.0, text: "甲\n乙\n丙".into() }];
        assert_eq!(remap_subs(&req)[0].text, "甲...", "输出字幕应限制行数");
    }

    #[test]
    fn output_direct_both() { check("t_direct", OutputMode::Both, ConcatMode::Direct); }
    #[test]
    fn output_fade_embed() { check("t_fade", OutputMode::Embed, ConcatMode::Fade); }
    #[test]
    fn output_crossfade_new() { check("t_cross", OutputMode::New, ConcatMode::Crossfade); }
    #[test]
    fn output_slide_none() { check("t_slide", OutputMode::None, ConcatMode::Slide); }
    #[test]
    fn output_blank_both() { check("t_blank", OutputMode::Both, ConcatMode::Blank); }
    #[test]
    fn progress_and_cancel_cleanup() {
        use std::sync::atomic::{AtomicU64, Ordering};
        let p = ensure_video();

        // 正常输出：进度回调最终到 100%
        let req = request(p.clone(), OutputMode::Embed, ConcatMode::Direct, "t_progress");
        let peak = Arc::new(AtomicU64::new(0));
        let peak2 = peak.clone();
        let res = run_output_with_progress(req, move |pct| {
            peak2.store(pct as u64, Ordering::SeqCst);
        }, &OutputController::new());
        assert!(matches!(res, OutputResult::Done(_)), "正常输出未完成: {:?}", res);
        assert!(peak.load(Ordering::SeqCst) >= 99, "进度未到 100%: {}", peak.load(Ordering::SeqCst));

        // 取消输出：返回 Cancelled，且不残留视频/字幕半成品
        let req2 = request(p, OutputMode::Both, ConcatMode::Direct, "t_cancel");
        let out_dir2 = req2.options.out_dir.clone();
        let ctrl = OutputController::new();
        ctrl.cancel();
        let res2 = run_output_with_progress(req2, |_| {}, &ctrl);
        assert!(matches!(res2, OutputResult::Cancelled), "取消未生效: {:?}", res2);
        assert!(!out_dir2.join("src_cut.mp4").exists(), "中止后残留视频");
        assert!(!out_dir2.join("src_cut.srt").exists(), "中止后残留字幕");
    }

}
